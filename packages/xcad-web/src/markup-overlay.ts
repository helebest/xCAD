import {
  MARKUP_SEMANTIC_COLORS,
  STAMP_PRESETS,
  isReviewLeaderV2Params,
  type AnnotationItem,
  type CadCamera,
  type MarkupGripHandle,
  type MarkupKind,
  type MarkupSemanticColor,
  type MarkupSessionManager,
  type MarkupStyle,
  type MarkupTextBorderStyle,
  type ReviewerRole,
} from '@xcad/sdk';
import { readSemanticTokenColor } from './search-highlight';

export const MARKUP_KIND_LABELS: Readonly<Record<MarkupKind, string>> = {
  text: '文字',
  'leader-arrow': '引线',
  'leader-ortho': '正交引线',
  'rev-cloud-rect': '矩形云线',
  'rev-cloud-poly': '云线',
  'rev-cloud-leader': '审图批注',
  line: '直线',
  arrow: '箭头',
  polyline: '多段线',
  rect: '矩形',
  circle: '正圆',
  ellipse: '椭圆',
  polygon: '多边形',
  highlighter: '荧光笔',
  freehand: '手绘线',
  stamp: '图章',
  'photo-pin': '图片',
};

export const MARKUP_COLOR_TOKENS: Readonly<Record<MarkupSemanticColor, string>> = {
  red: '--color-markup-red',
  amber: '--color-markup-amber',
  yellow: '--color-markup-yellow',
  emerald: '--color-markup-emerald',
  cyan: '--color-markup-cyan',
  blue: '--color-markup-blue',
  violet: '--color-markup-violet',
  contrast: '--color-markup-contrast',
};

export const MARKUP_COLOR_LABELS: Readonly<Record<MarkupSemanticColor, string>> = {
  red: '警示红',
  amber: '琥珀黄',
  yellow: '明黄色',
  emerald: '翠绿色',
  cyan: '青蓝色',
  blue: '信息蓝',
  violet: '紫罗兰',
  contrast: '自适应对比色',
};

export interface MarkupDraftOverlay {
  kind: MarkupKind;
  params: number[];
  style: MarkupStyle;
  contentText: string;
  /** When true, renders the draft at 100% solid opacity with no dashed ghost stroke (clouds & review stages). */
  solidPreview?: boolean;
  /** Optional open freehand rev-cloud draft path tessellated via WASM `tessellate_rev_cloud_draft(..., closed=false)`. */
  openCloudDraft?: {
    chordLen: number;
    points: readonly (readonly [number, number])[];
  };
}

export interface RemoteCursorState {
  clientId: string;
  displayName: string;
  role: ReviewerRole;
  targetX: number;
  targetY: number;
  renderX: number;
  renderY: number;
  colorKey: MarkupSemanticColor;
  updatedAtMs: number;
}

export interface RemoteGripGhostState {
  clientId: string;
  displayName: string;
  annotationId: string;
  viewportId?: number;
  kind: MarkupKind;
  params: number[];
  style: MarkupStyle;
  colorKey: MarkupSemanticColor;
}

export interface MarkupCollabOverlayData {
  remoteCursors?: readonly RemoteCursorState[];
  remoteGripGhosts?: readonly RemoteGripGhostState[];
}

export function pickPeerColorKey(clientId: string): MarkupSemanticColor {
  let hash = 0;
  for (let i = 0; i < clientId.length; i += 1) {
    hash = (hash * 31 + clientId.charCodeAt(i)) >>> 0;
  }
  const palette: readonly MarkupSemanticColor[] = ['cyan', 'violet', 'emerald', 'amber', 'blue', 'red'];
  return palette[hash % palette.length] ?? MARKUP_SEMANTIC_COLORS[0]!;
}

export function prefersReducedMotion(): boolean {
  if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') {
    return false;
  }
  return window.matchMedia('(prefers-reduced-motion: reduce)').matches;
}

/**
 * Reads the computed `--font-sans` stack from `:root` so Canvas 2D text never embeds raw font names
 * and strictly uses `400` or `500` weight per `ui_design_rules.md`.
 */
export function readCanvasSansFont(weight: 400 | 500, sizePx: number, minPx = 10): string {
  const clamped = Math.max(minPx, Math.min(48, Math.round(sizePx)));
  if (typeof window === 'undefined' || typeof document === 'undefined') {
    return `${weight} ${clamped}px`;
  }
  const family = window.getComputedStyle(document.documentElement).getPropertyValue('--font-sans').trim();
  return family ? `${weight} ${clamped}px ${family}` : `${weight} ${clamped}px`;
}

export function resolveMarkupColor(color: MarkupSemanticColor, paperLight = false): string {
  if (paperLight && color === 'contrast') {
    return 'black';
  }
  return readSemanticTokenColor(MARKUP_COLOR_TOKENS[color] ?? '--color-markup-red');
}

function resolveEffectiveFontPx(
  camera: CadCamera,
  style: MarkupStyle,
  fallbackPx = 14,
): number {
  if (
    typeof style.worldTextHeight === 'number' &&
    Number.isFinite(style.worldTextHeight) &&
    style.worldTextHeight > 0
  ) {
    return Math.max(10, Math.min(48, Math.round(style.worldTextHeight * camera.scale)));
  }
  return Math.max(10, Math.min(48, Math.round(style.fontSizePx || fallbackPx)));
}

function decodeReviewBorderStyle(
  style: MarkupStyle,
  params: readonly number[],
): MarkupTextBorderStyle {
  if (style.borderStyle) return style.borderStyle;
  if (isReviewLeaderV2Params(params)) {
    const code = Math.round(params[3] ?? 0);
    if (code === 1) return 'bottom-border';
    if (code === 2) return 'no-border';
    return 'all-border';
  }
  return 'all-border';
}

function measureMultilineTextPx(
  lines: readonly string[],
  fontPx: number,
  ctx?: CanvasRenderingContext2D | null,
  minPx = 10,
): { widthPx: number; heightPx: number; lineHeightPx: number } {
  const lineHeightPx = Math.max(minPx >= 10 ? 14 : Math.round(minPx * 1.25), Math.round(fontPx * 1.32));
  let maxW = 0;
  if (ctx) {
    ctx.save();
    ctx.font = readCanvasSansFont(500, fontPx, minPx);
    for (const line of lines) {
      maxW = Math.max(maxW, Math.ceil(ctx.measureText(line).width));
    }
    ctx.restore();
  } else {
    for (const line of lines) {
      let est = 0;
      for (const ch of line) {
        est += ch.charCodeAt(0) > 0x7f ? fontPx * 1.02 : fontPx * 0.62;
      }
      maxW = Math.max(maxW, Math.ceil(est));
    }
  }
  return {
    widthPx: Math.max(fontPx * 2, maxW),
    heightPx: Math.max(lineHeightPx, lines.length * lineHeightPx),
    lineHeightPx,
  };
}

let measureScratchCtx: CanvasRenderingContext2D | null = null;

function getMeasureScratchCtx(): CanvasRenderingContext2D | null {
  if (measureScratchCtx) return measureScratchCtx;
  if (typeof document === 'undefined') return null;
  try {
    const canvas = document.createElement('canvas');
    measureScratchCtx = canvas.getContext('2d');
  } catch {
    measureScratchCtx = null;
  }
  return measureScratchCtx;
}

/**
 * Computes exact WCS box `[minX, minY, maxX, maxY]` around `centerWcs` (or anchored top-left when
 * `anchorMode === 'top-left'`) matching the overlay renderer's dynamic WCS text metrics.
 */
export function computeMarkupTextBoxWcs(
  text: string,
  centerOrOriginWcs: readonly [number, number],
  cameraScale: number,
  worldTextHeight: number,
  options: { padded?: boolean; anchorMode?: 'center' | 'top-left' } = {},
): [number, number, number, number] {
  const safeScale = Math.max(1e-6, Number.isFinite(cameraScale) ? cameraScale : 1);
  const fontPx = Math.max(10, Math.min(48, Math.round(worldTextHeight * safeScale)));
  const rawLines = (text.trim().length > 0 ? text : '审图意见').split(/\r?\n/);
  const { widthPx, heightPx } = measureMultilineTextPx(rawLines, fontPx, getMeasureScratchCtx());
  const padX = options.padded === false ? 4 : 10;
  const padY = options.padded === false ? 2 : 6;
  const boxW = (widthPx + padX * 2) / safeScale;
  const boxH = (heightPx + padY * 2) / safeScale;
  if (options.anchorMode === 'top-left') {
    return [
      centerOrOriginWcs[0],
      centerOrOriginWcs[1] - boxH,
      centerOrOriginWcs[0] + boxW,
      centerOrOriginWcs[1],
    ];
  }
  return [
    centerOrOriginWcs[0] - boxW * 0.5,
    centerOrOriginWcs[1] - boxH * 0.5,
    centerOrOriginWcs[0] + boxW * 0.5,
    centerOrOriginWcs[1] + boxH * 0.5,
  ];
}

function drawCalloutBoxAndText(
  ctx: CanvasRenderingContext2D,
  boxLeft: number,
  boxTop: number,
  boxW: number,
  boxH: number,
  lines: readonly string[],
  fontPx: number,
  borderStyle: MarkupTextBorderStyle,
  borderColor: string,
  textColor: string,
  surfaceColor: string,
  lineWidth: number,
  alpha: number,
  fitToBox = false,
): void {
  const basePadX = borderStyle === 'no-border' ? 4 : 8;
  const basePadY = borderStyle === 'no-border' ? 2 : 5;
  let padX = fitToBox ? Math.min(basePadX, boxW * 0.12) : basePadX;
  let padY = fitToBox ? Math.min(basePadY, boxH * 0.14) : basePadY;
  let effectiveFontPx = fontPx;
  const minFontPx = fitToBox ? 5 : 10;
  let metrics = measureMultilineTextPx(lines, effectiveFontPx, ctx, minFontPx);
  let drawW = fitToBox ? boxW : Math.max(boxW, metrics.widthPx + padX * 2);
  let drawH = fitToBox ? boxH : Math.max(boxH, metrics.heightPx + padY * 2);
  const cx = boxLeft + boxW * 0.5;
  const cy = boxTop + boxH * 0.5;
  const left = fitToBox ? boxLeft : cx - drawW * 0.5;
  const top = fitToBox ? boxTop : cy - drawH * 0.5;

  if (fitToBox) {
    const availW = Math.max(1, drawW - padX * 2);
    const availH = Math.max(1, drawH - padY * 2);
    const ratioW = availW / Math.max(1, metrics.widthPx);
    const ratioH = availH / Math.max(1, metrics.heightPx);
    const scaleRatio = Math.min(1, ratioW, ratioH);
    if (scaleRatio < 0.999) {
      effectiveFontPx = Math.max(4, Math.floor(fontPx * scaleRatio));
      metrics = measureMultilineTextPx(lines, effectiveFontPx, ctx, minFontPx);
      padX = Math.max(1, Math.min(padX, (drawW - metrics.widthPx) * 0.5));
      padY = Math.max(1, Math.min(padY, (drawH - metrics.heightPx) * 0.5));
    }
  }

  ctx.save();
  if (borderStyle === 'all-border') {
    ctx.globalAlpha = alpha * 0.88;
    ctx.fillStyle = surfaceColor;
    ctx.fillRect(left, top, drawW, drawH);
    ctx.globalAlpha = alpha;
    ctx.strokeStyle = borderColor;
    ctx.lineWidth = Math.max(1, Math.min(4, lineWidth));
    ctx.strokeRect(left, top, drawW, drawH);
  } else if (borderStyle === 'bottom-border') {
    ctx.globalAlpha = alpha;
    ctx.strokeStyle = borderColor;
    ctx.lineWidth = Math.max(1.2, Math.min(4, lineWidth));
    ctx.beginPath();
    ctx.moveTo(left, top + drawH);
    ctx.lineTo(left + drawW, top + drawH);
    ctx.stroke();
  }

  if (!fitToBox || (effectiveFontPx >= 5 && drawH >= 6 && drawW >= 8)) {
    if (fitToBox) {
      ctx.beginPath();
      ctx.rect(left, top, drawW, drawH);
      ctx.clip();
    }
    ctx.globalAlpha = alpha;
    ctx.fillStyle = textColor;
    ctx.font = readCanvasSansFont(500, effectiveFontPx, minFontPx);
    ctx.textAlign = 'left';
    ctx.textBaseline = 'middle';
    const lineStep = fitToBox
      ? Math.min(metrics.lineHeightPx, Math.max(effectiveFontPx * 1.15, (drawH - padY * 2) / Math.max(1, lines.length)))
      : metrics.lineHeightPx;
    const startY = cy - ((lines.length - 1) * lineStep) * 0.5;
    const maxTextW = Math.max(1, drawW - padX * 2);
    for (let i = 0; i < lines.length; i += 1) {
      ctx.fillText(lines[i]!, left + padX, startY + i * lineStep, fitToBox ? maxTextW : undefined);
    }
  }
  ctx.restore();
}

function drawTessellatedGeometry(
  ctx: CanvasRenderingContext2D,
  camera: CadCamera,
  kind: MarkupKind,
  lines: Float64Array,
  fills: Float64Array,
  params: readonly number[],
  style: MarkupStyle,
  contentText: string,
  color: string,
  haloColor: string,
  surfaceColor: string,
  paperLight: boolean,
  isSelected: boolean,
  isDraft: boolean,
  solidDraft = false,
  attachmentCount = 0,
  suppressTextBox = false,
): void {
  const rawOpacity = style.opacity ?? 1;
  const baseAlpha = Number.isFinite(rawOpacity) ? Math.max(0, Math.min(1, rawOpacity)) : 1;
  const lineWidth = Math.max(1, Math.min(10, style.lineWidthPx || 2)) + (isSelected ? 0.6 : 0);

  // 1. Filled triangles (arrowheads, highlighter ribbons, bordered text boxes, stamp emblems)
  if (fills.length >= 6) {
    ctx.save();
    ctx.fillStyle = color;
    if (kind === 'highlighter') {
      ctx.globalAlpha = baseAlpha * 0.28;
    } else if (kind === 'text') {
      ctx.globalAlpha = baseAlpha * 0.14;
    } else {
      ctx.globalAlpha = baseAlpha * (isDraft && !solidDraft ? 0.72 : 0.96);
    }
    ctx.beginPath();
    for (let i = 0; i + 5 < fills.length; i += 6) {
      const a = camera.worldToScreen(fills[i]!, fills[i + 1]!);
      const b = camera.worldToScreen(fills[i + 2]!, fills[i + 3]!);
      const c = camera.worldToScreen(fills[i + 4]!, fills[i + 5]!);
      ctx.moveTo(a[0], a[1]);
      ctx.lineTo(b[0], b[1]);
      ctx.lineTo(c[0], c[1]);
      ctx.closePath();
    }
    ctx.fill();
    ctx.restore();
  }

  // 2. Vector line segments (skip thin centerline for highlighter so round-cap ribbon stays clean)
  if (lines.length >= 4 && kind !== 'highlighter') {
    ctx.save();
    ctx.lineJoin = 'round';
    ctx.lineCap = 'round';
    if (isDraft && !solidDraft) {
      ctx.setLineDash([6, 4]);
    }
    const traceLines = () => {
      ctx.beginPath();
      for (let i = 0; i + 3 < lines.length; i += 4) {
        const a = camera.worldToScreen(lines[i]!, lines[i + 1]!);
        const b = camera.worldToScreen(lines[i + 2]!, lines[i + 3]!);
        ctx.moveTo(a[0], a[1]);
        ctx.lineTo(b[0], b[1]);
      }
    };

    if (isSelected) {
      ctx.strokeStyle = haloColor;
      ctx.lineWidth = lineWidth + 2.5;
      ctx.globalAlpha = 0.75;
      traceLines();
      ctx.stroke();
    }

    ctx.strokeStyle = color;
    ctx.lineWidth = lineWidth;
    ctx.globalAlpha = baseAlpha * (isDraft && !solidDraft ? 0.85 : 1);
    traceLines();
    ctx.stroke();
    ctx.restore();
  }

  // 3. Text & callout labels
  if (isDraft && suppressTextBox && (kind === 'text' || kind === 'leader-arrow' || kind === 'leader-ortho' || kind === 'rev-cloud-leader')) {
    return;
  }
  if (kind === 'text' && params.length >= 4) {
    const label = contentText.trim() || (isDraft ? '输入批注文字...' : '批注文字');
    const isBordered = (params[4] ?? 0) !== 0;
    const minX = Math.min(params[0]!, params[2]!);
    const maxX = Math.max(params[0]!, params[2]!);
    const minY = Math.min(params[1]!, params[3]!);
    const maxY = Math.max(params[1]!, params[3]!);
    const topLeft = camera.worldToScreen(minX, maxY);
    const bottomRight = camera.worldToScreen(maxX, minY);
    const boxLeft = Math.min(topLeft[0], bottomRight[0]);
    const boxTop = Math.min(topLeft[1], bottomRight[1]);
    const boxW = Math.max(20, Math.abs(bottomRight[0] - topLeft[0]));
    const boxH = Math.max(16, Math.abs(bottomRight[1] - topLeft[1]));
    const fontPx = resolveEffectiveFontPx(camera, style, 14);
    const textLines = label.split(/\r?\n/);
    const lineHeightPx = Math.max(14, Math.round(fontPx * 1.3));
    ctx.save();
    ctx.fillStyle = color;
    ctx.globalAlpha = baseAlpha;
    ctx.textBaseline = 'middle';
    ctx.textAlign = 'left';
    if (isBordered) {
      const fittedFontPx = Math.min(fontPx, Math.max(10, Math.floor(boxH * 0.68)));
      ctx.beginPath();
      ctx.rect(boxLeft, boxTop, boxW, boxH);
      ctx.clip();
      ctx.font = readCanvasSansFont(500, fittedFontPx);
      ctx.fillText(label, boxLeft + 6, boxTop + boxH * 0.5, Math.max(12, boxW - 12));
    } else {
      ctx.font = readCanvasSansFont(500, fontPx);
      const startY = boxTop + boxH * 0.5 - ((textLines.length - 1) * lineHeightPx) * 0.5;
      for (let i = 0; i < textLines.length; i += 1) {
        ctx.fillText(textLines[i]!, boxLeft + 2, startY + i * lineHeightPx);
      }
    }
    ctx.restore();
  } else if ((kind === 'leader-arrow' || kind === 'leader-ortho') && params.length >= 6) {
    const label = contentText.trim();
    if (label) {
      const n = params.length;
      const lastX = params[n - 2]!;
      const lastY = params[n - 1]!;
      const prevX = params[n - 4]!;
      const dirX = lastX >= prevX ? 1 : -1;
      const land = camera.worldToScreen(lastX, lastY);
      const fontPx = resolveEffectiveFontPx(camera, style, 14);
      const textLines = label.split(/\r?\n/);
      const borderStyle: MarkupTextBorderStyle =
        style.borderStyle ?? (kind === 'leader-arrow' ? 'all-border' : 'no-border');
      const textColor = style.textColor
        ? resolveMarkupColor(style.textColor, paperLight)
        : kind === 'leader-arrow' && style.borderStyle
          ? resolveMarkupColor('contrast', paperLight)
          : color;
      if (borderStyle === 'no-border') {
        ctx.save();
        ctx.font = readCanvasSansFont(500, fontPx);
        ctx.fillStyle = textColor;
        ctx.globalAlpha = baseAlpha;
        ctx.textBaseline = 'bottom';
        ctx.textAlign = dirX >= 0 ? 'left' : 'right';
        ctx.fillText(label, land[0] + dirX * 6, land[1] - 4);
        ctx.restore();
      } else {
        const metrics = measureMultilineTextPx(textLines, fontPx, ctx);
        const boxW = metrics.widthPx + 16;
        const boxH = metrics.heightPx + 10;
        const boxLeft = dirX >= 0 ? land[0] + 4 : land[0] - 4 - boxW;
        const boxTop = land[1] - boxH * 0.5;
        drawCalloutBoxAndText(
          ctx,
          boxLeft,
          boxTop,
          boxW,
          boxH,
          textLines,
          fontPx,
          borderStyle,
          color,
          textColor,
          surfaceColor,
          lineWidth,
          baseAlpha,
        );
      }
    }
  } else if (kind === 'rev-cloud-leader' && isReviewLeaderV2Params(params)) {
    const label = contentText.trim() || (isDraft ? '审图意见' : '');
    const tbMinX = Math.min(params[4]!, params[6]!);
    const tbMaxX = Math.max(params[4]!, params[6]!);
    const tbMinY = Math.min(params[5]!, params[7]!);
    const tbMaxY = Math.max(params[5]!, params[7]!);
    const c00 = camera.worldToScreen(tbMinX, tbMinY);
    const c10 = camera.worldToScreen(tbMaxX, tbMinY);
    const c11 = camera.worldToScreen(tbMaxX, tbMaxY);
    const c01 = camera.worldToScreen(tbMinX, tbMaxY);
    const boxLeft = Math.min(c00[0], c10[0], c11[0], c01[0]);
    const boxRight = Math.max(c00[0], c10[0], c11[0], c01[0]);
    const boxTop = Math.min(c00[1], c10[1], c11[1], c01[1]);
    const boxBottom = Math.max(c00[1], c10[1], c11[1], c01[1]);
    const boxW = Math.max(2, boxRight - boxLeft);
    const boxH = Math.max(2, boxBottom - boxTop);
    const borderStyle = decodeReviewBorderStyle(style, params);
    const fontPx = resolveEffectiveFontPx(camera, style, 14);
    const textColor = resolveMarkupColor(style.textColor ?? 'contrast', paperLight);
    if (label || borderStyle !== 'no-border') {
      const textLines = label ? label.split(/\r?\n/) : [''];
      drawCalloutBoxAndText(
        ctx,
        boxLeft,
        boxTop,
        boxW,
        boxH,
        textLines,
        fontPx,
        borderStyle,
        color,
        textColor,
        surfaceColor,
        lineWidth,
        isDraft && !contentText.trim() ? baseAlpha * 0.85 : baseAlpha,
        true,
      );
    }
  } else if (kind === 'rev-cloud-leader' && params.length >= 9) {
    const label = contentText.trim();
    if (label) {
      let cx: number;
      let landX: number;
      let landY: number;
      if (params.length >= 11) {
        landX = params[3]!;
        landY = params[4]!;
        let sumX = 0;
        let cnt = 0;
        for (let i = 5; i + 1 < params.length; i += 2) {
          sumX += params[i]!;
          cnt += 1;
        }
        cx = cnt > 0 ? sumX / cnt : landX;
      } else {
        cx = 0.5 * (params[3]! + params[5]!);
        landX = params[7]!;
        landY = params[8]!;
      }
      const dirX = landX >= cx ? 1 : -1;
      const land = camera.worldToScreen(landX, landY);
      ctx.save();
      ctx.font = readCanvasSansFont(500, style.fontSizePx || 13);
      ctx.fillStyle = color;
      ctx.globalAlpha = baseAlpha;
      ctx.textBaseline = 'bottom';
      ctx.textAlign = dirX >= 0 ? 'left' : 'right';
      ctx.fillText(label, land[0] + dirX * 6, land[1] - 4);
      ctx.restore();
    }
  } else if (kind === 'stamp' && params.length >= 5) {
    const cx = params[0]!;
    const cy = params[1]!;
    const radiusWcs = Math.abs(params[2]!);
    const rotationRad = params[3]!;
    const presetCode = Math.round(params[4]!);
    const presetDesc = STAMP_PRESETS.find((p) => p.code === presetCode) ?? STAMP_PRESETS[0]!;
    const title = (style.stampTitle?.trim() || contentText.trim() || presetDesc.label).slice(0, 12);
    const meta = [style.stampAuthor?.trim(), style.stampDate?.trim()].filter(Boolean).join(' · ');
    const screenCenter = camera.worldToScreen(cx, cy);
    const radiusPx = Math.max(12, radiusWcs * camera.scale);

    ctx.save();
    ctx.translate(screenCenter[0], screenCenter[1]);
    ctx.rotate(-rotationRad);
    ctx.fillStyle = color;
    ctx.globalAlpha = baseAlpha * (isDraft ? 0.8 : 0.96);
    ctx.textAlign = 'center';
    ctx.textBaseline = 'middle';
    const titleSize = Math.max(10, Math.min(24, Math.round(radiusPx * 0.28)));
    ctx.font = readCanvasSansFont(500, titleSize);
    ctx.fillText(title, 0, 0, radiusPx * 1.55);
    if (meta && radiusPx >= 26) {
      const metaSize = Math.max(9, Math.min(13, Math.round(radiusPx * 0.16)));
      ctx.font = readCanvasSansFont(400, metaSize);
      ctx.fillText(meta, 0, radiusPx * 0.48, radiusPx * 1.35);
    }
    ctx.restore();
  } else if (kind === 'photo-pin' && params.length >= 3) {
    const ax = params[0]!;
    const ay = params[1]!;
    const pinR = Math.max(1e-4, Math.abs(params[2]!));
    const headScreen = camera.worldToScreen(ax, ay + 1.55 * pinR);
    const rPx = Math.max(10, Math.min(34, pinR * camera.scale));
    ctx.save();
    ctx.globalAlpha = baseAlpha * (isDraft ? 0.8 : 0.98);
    // Compact vector camera silhouette centered on the teardrop head
    const cw = Math.max(8, rPx * 0.9);
    const ch = Math.max(6, cw * 0.68);
    ctx.strokeStyle = color;
    ctx.lineWidth = 1.4;
    ctx.strokeRect(headScreen[0] - cw * 0.5, headScreen[1] - ch * 0.5, cw, ch);
    ctx.beginPath();
    ctx.arc(headScreen[0], headScreen[1], ch * 0.28, 0, Math.PI * 2);
    ctx.stroke();

    // Photo count badge (e.g. "2") when one or more attachments exist
    if (attachmentCount > 0) {
      const badgeR = 8;
      const bx = headScreen[0] + rPx * 0.78;
      const by = headScreen[1] - rPx * 0.78;
      ctx.beginPath();
      ctx.arc(bx, by, badgeR, 0, Math.PI * 2);
      ctx.fillStyle = color;
      ctx.fill();
      ctx.strokeStyle = haloColor;
      ctx.lineWidth = 1.4;
      ctx.stroke();
      ctx.fillStyle = haloColor;
      ctx.font = readCanvasSansFont(500, 10);
      ctx.textAlign = 'center';
      ctx.textBaseline = 'middle';
      ctx.fillText(String(attachmentCount), bx, by + 0.5);
    }

    const caption = contentText.trim();
    if (caption) {
      ctx.font = readCanvasSansFont(500, 12);
      ctx.fillStyle = color;
      ctx.textAlign = 'left';
      ctx.textBaseline = 'middle';
      ctx.fillText(caption.slice(0, 24), headScreen[0] + rPx + 8, headScreen[1]);
    }
    ctx.restore();
  }
}

function drawControlGrips(
  ctx: CanvasRenderingContext2D,
  camera: CadCamera,
  grips: readonly MarkupGripHandle[],
  gripFill: string,
  gripHalo: string,
): void {
  ctx.save();
  for (const g of grips) {
    const [sx, sy] = camera.worldToScreen(g.x, g.y);
    ctx.fillStyle = gripFill;
    ctx.strokeStyle = gripHalo;
    ctx.lineWidth = 1.6;
    if (g.kind === 3 || g.kind === 4 || g.kind === 5) {
      ctx.beginPath();
      ctx.arc(sx, sy, 4.5, 0, Math.PI * 2);
      ctx.fill();
      ctx.stroke();
    } else {
      ctx.fillRect(sx - 4, sy - 4, 8, 8);
      ctx.strokeRect(sx - 4, sy - 4, 8, 8);
    }
  }
  ctx.restore();
}

function withViewportClip(
  ctx: CanvasRenderingContext2D,
  camera: CadCamera,
  clipPoly: readonly [number, number][] | null,
  draw: () => void,
): void {
  if (clipPoly && clipPoly.length >= 3) {
    ctx.save();
    ctx.beginPath();
    const first = camera.worldToScreen(clipPoly[0]![0], clipPoly[0]![1]);
    ctx.moveTo(first[0], first[1]);
    for (let i = 1; i < clipPoly.length; i += 1) {
      const pt = camera.worldToScreen(clipPoly[i]![0], clipPoly[i]![1]);
      ctx.lineTo(pt[0], pt[1]);
    }
    ctx.closePath();
    ctx.clip('evenodd');
    draw();
    ctx.restore();
  } else {
    draw();
  }
}

function drawDriftGuides(
  ctx: CanvasRenderingContext2D,
  camera: CadCamera,
  items: readonly AnnotationItem[],
  warningColor: string,
  dangerColor: string,
  surfaceColor: string,
  getViewportClipPolygonWcs?: (viewportId: number) => readonly [number, number][] | null,
): void {
  for (const item of items) {
    const drift = item.drift;
    if (!drift || drift.driftPending) continue;
    if (drift.state === 'moved' && drift.suggestedDeltaWcs) {
      const clipPoly =
        item.anchor.viewportId > 0 && getViewportClipPolygonWcs
          ? getViewportClipPolygonWcs(item.anchor.viewportId)
          : null;
      withViewportClip(ctx, camera, clipPoly, () => {
        const [ax, ay] = item.anchor.anchorWcs;
        const [dx, dy] = drift.suggestedDeltaWcs!;
        const toX = ax + dx;
        const toY = ay + dy;
        const start = camera.worldToScreen(ax, ay);
        const end = camera.worldToScreen(toX, toY);

        ctx.save();
        ctx.strokeStyle = warningColor;
        ctx.fillStyle = warningColor;
        ctx.lineWidth = 1.6;
        ctx.setLineDash([5, 4]);

        // Target moved entity bbox highlight
        if (drift.currentBboxWcs) {
          const [bx0, by0, bx1, by1] = drift.currentBboxWcs;
          const pTL = camera.worldToScreen(Math.min(bx0, bx1), Math.max(by0, by1));
          const pBR = camera.worldToScreen(Math.max(bx0, bx1), Math.min(by0, by1));
          ctx.strokeRect(
            Math.min(pTL[0], pBR[0]),
            Math.min(pTL[1], pBR[1]),
            Math.max(4, Math.abs(pBR[0] - pTL[0])),
            Math.max(4, Math.abs(pBR[1] - pTL[1])),
          );
        }

        // Dashed guide line from old anchor to moved target
        ctx.beginPath();
        ctx.moveTo(start[0], start[1]);
        ctx.lineTo(end[0], end[1]);
        ctx.stroke();

        // Solid arrowhead at destination
        const vx = end[0] - start[0];
        const vy = end[1] - start[1];
        const len = Math.hypot(vx, vy);
        if (len >= 4) {
          const ux = vx / len;
          const uy = vy / len;
          const headLen = 8;
          const headW = 4;
          ctx.setLineDash([]);
          ctx.beginPath();
          ctx.moveTo(end[0], end[1]);
          ctx.lineTo(end[0] - ux * headLen - uy * headW, end[1] - uy * headLen + ux * headW);
          ctx.lineTo(end[0] - ux * headLen + uy * headW, end[1] - uy * headLen - ux * headW);
          ctx.closePath();
          ctx.fill();
        }
        ctx.restore();
      });
    } else if (drift.state === 'reshaped' || drift.state === 'missing_entity') {
      const clipPoly =
        item.anchor.viewportId > 0 && getViewportClipPolygonWcs
          ? getViewportClipPolygonWcs(item.anchor.viewportId)
          : null;
      withViewportClip(ctx, camera, clipPoly, () => {
        const [ax, ay] = item.anchor.anchorWcs;
        const [sx, sy] = camera.worldToScreen(ax, ay);
        const badgeColor = drift.state === 'missing_entity' ? dangerColor : warningColor;
        const badgeText = drift.state === 'missing_entity' ? '图元已删' : '图元已改形';
        ctx.save();
        ctx.font = readCanvasSansFont(500, 10);
        const textW = Math.ceil(ctx.measureText(badgeText).width);
        const padX = 5;
        const boxW = textW + padX * 2;
        const boxH = 16;
        const bx = sx + 6;
        const by = sy - boxH - 4;
        ctx.fillStyle = surfaceColor;
        ctx.strokeStyle = badgeColor;
        ctx.lineWidth = 1.2;
        ctx.fillRect(bx, by, boxW, boxH);
        ctx.strokeRect(bx, by, boxW, boxH);
        ctx.fillStyle = badgeColor;
        ctx.textBaseline = 'middle';
        ctx.textAlign = 'left';
        ctx.fillText(badgeText, bx + padX, by + boxH * 0.5);
        ctx.restore();
      });
    }
  }
}

function drawRemoteGripGhosts(
  ctx: CanvasRenderingContext2D,
  camera: CadCamera,
  manager: MarkupSessionManager,
  ghosts: readonly RemoteGripGhostState[],
  haloColor: string,
  surfaceColor: string,
  getViewportClipPolygonWcs?: (viewportId: number) => readonly [number, number][] | null,
): void {
  for (const ghost of ghosts) {
    const tess = manager.tessellateRaw(ghost.kind, ghost.params);
    if (!tess) continue;
    const clipPoly =
      (ghost.viewportId ?? 0) > 0 && getViewportClipPolygonWcs
        ? getViewportClipPolygonWcs(ghost.viewportId!)
        : null;
    const color = resolveMarkupColor(ghost.colorKey);
    const ghostStyle: MarkupStyle = {
      ...ghost.style,
      opacity: Math.min(0.55, (ghost.style.opacity ?? 1) * 0.55),
    };
    withViewportClip(ctx, camera, clipPoly, () => {
      drawTessellatedGeometry(
        ctx,
        camera,
        ghost.kind,
        tess.lines,
        tess.fills,
        ghost.params,
        ghostStyle,
        '',
        color,
        haloColor,
        surfaceColor,
        false,
        false,
        true,
        false,
      );

      const [minX, , , maxY] = tess.bboxWcs;
      const [sx, sy] = camera.worldToScreen(minX, maxY);
      const label = `${ghost.displayName} 正在拖拽`;
      ctx.save();
      ctx.font = readCanvasSansFont(500, 11);
      const tw = Math.ceil(ctx.measureText(label).width);
      const boxW = tw + 10;
      const boxH = 18;
      const bx = Math.max(4, Math.min(camera.viewportWidth - boxW - 4, sx));
      const by = Math.max(4, sy - boxH - 6);
      ctx.fillStyle = surfaceColor;
      ctx.strokeStyle = color;
      ctx.lineWidth = 1.2;
      ctx.fillRect(bx, by, boxW, boxH);
      ctx.strokeRect(bx, by, boxW, boxH);
      ctx.fillStyle = color;
      ctx.textBaseline = 'middle';
      ctx.textAlign = 'left';
      ctx.fillText(label, bx + 5, by + boxH * 0.5);
      ctx.restore();
    });
  }
}

function drawRemoteCursors(
  ctx: CanvasRenderingContext2D,
  camera: CadCamera,
  cursors: readonly RemoteCursorState[],
  surfaceColor: string,
  fgColor: string,
): void {
  for (const cursor of cursors) {
    const [sx, sy] = camera.worldToScreen(cursor.renderX, cursor.renderY);
    if (
      sx < -40 ||
      sy < -40 ||
      sx > camera.viewportWidth + 40 ||
      sy > camera.viewportHeight + 40
    ) {
      continue;
    }
    const color = resolveMarkupColor(cursor.colorKey);
    ctx.save();
    // Crisp CAD cursor arrow
    ctx.beginPath();
    ctx.moveTo(sx, sy);
    ctx.lineTo(sx + 11, sy + 7);
    ctx.lineTo(sx + 6, sy + 8.5);
    ctx.lineTo(sx + 4, sy + 14);
    ctx.closePath();
    ctx.fillStyle = color;
    ctx.fill();
    ctx.strokeStyle = surfaceColor;
    ctx.lineWidth = 1.2;
    ctx.stroke();

    // Nameplate tag beside cursor
    const label = cursor.displayName.slice(0, 16) || '审图员';
    ctx.font = readCanvasSansFont(500, 11);
    const tw = Math.ceil(ctx.measureText(label).width);
    const padX = 6;
    const boxW = tw + padX * 2;
    const boxH = 19;
    const bx = sx + 12;
    const by = sy + 12;

    ctx.fillStyle = surfaceColor;
    ctx.strokeStyle = color;
    ctx.lineWidth = 1.2;
    ctx.fillRect(bx, by, boxW, boxH);
    ctx.strokeRect(bx, by, boxW, boxH);

    // Leading color bar inside nameplate
    ctx.fillStyle = color;
    ctx.fillRect(bx, by, 3, boxH);

    ctx.fillStyle = fgColor;
    ctx.textBaseline = 'middle';
    ctx.textAlign = 'left';
    ctx.fillText(label, bx + padX + 1, by + boxH * 0.5);
    ctx.restore();
  }
}

/**
 * Draws all visible parametric markups, active blue Control Grips, live creation draft,
 * 5-state drift guides, remote Grip drag ghost geometry, and remote reviewer cursor nameplates
 * onto a DPR-scaled 2D overlay canvas using semantic CSS tokens exclusively.
 */
export interface DrawMarkupOverlayOptions {
  /** Override backing-store DPR (pass `1` for offscreen high-DPI capture canvases). */
  dprOverride?: number;
  /** Use crisp light-paper halo (`white`) & dark text (`black`) when compositing onto white print paper. */
  paperLight?: boolean;
  /** When true, skips Canvas draft callout box & text rendering so the WYSIWYG DOM textarea renders with zero overlap. */
  suppressDraftTextBox?: boolean;
}

export function drawMarkupOverlay(
  canvas: HTMLCanvasElement,
  camera: CadCamera,
  manager: MarkupSessionManager,
  items: readonly AnnotationItem[],
  selectedId: string | null,
  visible: boolean,
  draft: MarkupDraftOverlay | null,
  getViewportClipPolygonWcs?: (viewportId: number) => readonly [number, number][] | null,
  collab?: MarkupCollabOverlayData,
  options?: DrawMarkupOverlayOptions,
): number {
  const dpr =
    options?.dprOverride !== undefined && Number.isFinite(options.dprOverride) && options.dprOverride > 0
      ? options.dprOverride
      : typeof window !== 'undefined'
        ? Math.max(1, window.devicePixelRatio || 1)
        : 1;
  const cssW = Math.max(1, Math.round(camera.viewportWidth));
  const cssH = Math.max(1, Math.round(camera.viewportHeight));
  const pxW = Math.round(cssW * dpr);
  const pxH = Math.round(cssH * dpr);

  if (canvas.width !== pxW) canvas.width = pxW;
  if (canvas.height !== pxH) canvas.height = pxH;

  const ctx = canvas.getContext('2d');
  if (!ctx) return 0;

  ctx.save();
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  ctx.clearRect(0, 0, pxW, pxH);

  const remoteCursors = collab?.remoteCursors ?? [];
  const remoteGhosts = collab?.remoteGripGhosts ?? [];
  if (!visible && !draft && remoteCursors.length === 0 && remoteGhosts.length === 0) {
    ctx.restore();
    return 0;
  }

  const paperLight = Boolean(options?.paperLight);
  const haloColor = paperLight ? 'white' : readSemanticTokenColor('--color-background');
  const gripBlue = readSemanticTokenColor('--color-markup-blue');
  const surfaceColor = paperLight ? 'white' : readSemanticTokenColor('--color-surface-elevated');
  const fgColor = paperLight ? 'black' : readSemanticTokenColor('--color-foreground');
  const warningColor = readSemanticTokenColor('--color-status-warning');
  const dangerColor = readSemanticTokenColor('--color-status-danger');

  ctx.scale(dpr, dpr);

  let drawn = 0;
  let selectedGrips: MarkupGripHandle[] | null = null;
  let selectedClipPoly: readonly [number, number][] | null = null;
  const clipCache = new Map<number, readonly [number, number][] | null>();
  const resolveClip = getViewportClipPolygonWcs
    ? (viewportId: number): readonly [number, number][] | null => {
        if (viewportId <= 0) return null;
        if (clipCache.has(viewportId)) {
          return clipCache.get(viewportId) ?? null;
        }
        const poly = getViewportClipPolygonWcs(viewportId) ?? null;
        clipCache.set(viewportId, poly);
        return poly;
      }
    : undefined;

  if (visible) {
    for (const item of items) {
      const tess = manager.tessellate(item);
      if (!tess) continue;
      const isSelected = item.annotationId === selectedId;
      const color = resolveMarkupColor(item.style.color, paperLight);

      const clipPoly = resolveClip ? resolveClip(item.anchor.viewportId) : null;

      if (clipPoly && clipPoly.length >= 3) {
        ctx.save();
        ctx.beginPath();
        const first = camera.worldToScreen(clipPoly[0]![0], clipPoly[0]![1]);
        ctx.moveTo(first[0], first[1]);
        for (let i = 1; i < clipPoly.length; i += 1) {
          const pt = camera.worldToScreen(clipPoly[i]![0], clipPoly[i]![1]);
          ctx.lineTo(pt[0], pt[1]);
        }
        ctx.closePath();
        ctx.clip('evenodd');
      }

      const activeDrag = manager.getActiveGripDrag();
      const effectiveParams =
        activeDrag && activeDrag.annotationId === item.annotationId
          ? activeDrag.previewParams
          : item.geometry.params;

      drawTessellatedGeometry(
        ctx,
        camera,
        item.kind,
        tess.lines,
        tess.fills,
        effectiveParams,
        item.style,
        item.contentText,
        color,
        haloColor,
        surfaceColor,
        paperLight,
        isSelected,
        false,
        false,
        item.attachments?.length ?? 0,
      );

      if (clipPoly && clipPoly.length >= 3) {
        ctx.restore();
      }

      if (isSelected) {
        selectedGrips = tess.grips;
        selectedClipPoly = clipPoly;
      }
      drawn += 1;
    }

    drawDriftGuides(
      ctx,
      camera,
      items,
      warningColor,
      dangerColor,
      surfaceColor,
      resolveClip,
    );
  }

  if (draft && !(draft.kind === 'text' && options?.suppressDraftTextBox)) {
    if (draft.openCloudDraft && draft.openCloudDraft.points.length >= 2) {
      const pts = draft.openCloudDraft.points;
      const flat = new Float64Array(pts.length * 2);
      for (let i = 0; i < pts.length; i += 1) {
        flat[i * 2] = pts[i]![0];
        flat[i * 2 + 1] = pts[i]![1];
      }
      const lines = manager.tessellateRevCloudDraft(draft.openCloudDraft.chordLen, flat, false);
      if (lines && lines.length >= 4) {
        const color = resolveMarkupColor(draft.style.color, paperLight);
        const rawOpacity = draft.style.opacity ?? 1;
        const baseAlpha = Number.isFinite(rawOpacity) ? Math.max(0, Math.min(1, rawOpacity)) : 1;
        ctx.save();
        ctx.strokeStyle = color;
        ctx.lineWidth = Math.max(1, Math.min(10, draft.style.lineWidthPx || 2));
        ctx.lineJoin = 'round';
        ctx.lineCap = 'round';
        ctx.globalAlpha = baseAlpha;
        ctx.beginPath();
        for (let i = 0; i + 3 < lines.length; i += 4) {
          const a = camera.worldToScreen(lines[i]!, lines[i + 1]!);
          const b = camera.worldToScreen(lines[i + 2]!, lines[i + 3]!);
          ctx.moveTo(a[0], a[1]);
          ctx.lineTo(b[0], b[1]);
        }
        ctx.stroke();
        ctx.restore();
      }
    } else {
      const tess = manager.tessellateRaw(draft.kind, draft.params);
      if (tess) {
        const color = resolveMarkupColor(draft.style.color, paperLight);
        drawTessellatedGeometry(
          ctx,
          camera,
          draft.kind,
          tess.lines,
          tess.fills,
          draft.params,
          draft.style,
          draft.contentText,
          color,
          haloColor,
          surfaceColor,
          paperLight,
          false,
          true,
          Boolean(draft.solidPreview),
          0,
          Boolean(options?.suppressDraftTextBox),
        );
      }
    }
  }

  // Draw blue Control Grips on top, honoring the selected markup's paper-space viewport clip.
  if (visible && selectedGrips && selectedGrips.length > 0) {
    withViewportClip(ctx, camera, selectedClipPoly, () => {
      drawControlGrips(ctx, camera, selectedGrips!, gripBlue, haloColor);
    });
  }

  // Draw transient remote Grip drag ghosts (gated by Hide All) & remote reviewer cursor nameplates on top.
  if (visible && remoteGhosts.length > 0) {
    drawRemoteGripGhosts(
      ctx,
      camera,
      manager,
      remoteGhosts,
      haloColor,
      surfaceColor,
      resolveClip,
    );
  }
  if (remoteCursors.length > 0) {
    drawRemoteCursors(ctx, camera, remoteCursors, surfaceColor, fgColor);
  }

  ctx.restore();
  return drawn;
}

export interface CloudClickCloseState {
  atMs: number;
  screenX: number;
  screenY: number;
}

/**
 * Returns `true` when a `click` arriving on an empty multi-vertex cloud draft immediately
 * after click-back-to-start closure (`<= 14px`) is the trailing second click of a double-click
 * gesture and must be suppressed so it neither selects the committed cloud nor starts a 1-point draft.
 */
export function shouldConsumePostCloudCloseClick(
  lastClose: CloudClickCloseState | null,
  currentScreenX: number,
  currentScreenY: number,
  nowMs: number,
  clickDetail: number,
): boolean {
  if (!lastClose) return false;
  if (clickDetail >= 2) return true;
  return (
    nowMs - lastClose.atMs <= 400 &&
    Math.hypot(currentScreenX - lastClose.screenX, currentScreenY - lastClose.screenY) <= 14
  );
}
