import {
  SNAP_MASK_CENTER,
  SNAP_MASK_ENDPOINT,
  SNAP_MASK_INTERSECTION,
  SNAP_MASK_MIDPOINT,
  SNAP_MASK_NEAREST,
  SNAP_MASK_PERPENDICULAR,
  SNAP_MASK_QUADRANT,
  type CadCamera,
  type SnapKindName,
  type SnapQueryResult,
  type WorldCoords,
} from '@xcad/sdk';
import { readSemanticTokenColor } from './search-highlight';

export const SNAP_KIND_LABELS: Record<SnapKindName, string> = {
  endpoint: '端点',
  midpoint: '中点',
  center: '圆心',
  quadrant: '象限点',
  intersection: '交点',
  perpendicular: '垂足',
  nearest: '最近点',
};

export const SNAP_KIND_SYMBOLS: Record<SnapKindName, string> = {
  endpoint: '□',
  midpoint: '△',
  center: '○',
  quadrant: '◇',
  intersection: '×',
  perpendicular: '⊥',
  nearest: '⋈',
};

export type SnapModeGroupId = 'geometry' | 'curve';

export interface SnapModeDescriptor {
  id: SnapKindName;
  bit: number;
  label: string;
  symbol: string;
  group: SnapModeGroupId;
  description: string;
}

/**
 * Default precision OSnap bitmask: 5 exact geometric keypoints
 * (endpoint, midpoint, intersection, perpendicular, center).
 * Nearest and quadrant stay off by default to prevent noisy edge hijacking.
 */
export const SNAP_MASK_RECOMMENDED =
  SNAP_MASK_ENDPOINT |
  SNAP_MASK_MIDPOINT |
  SNAP_MASK_INTERSECTION |
  SNAP_MASK_PERPENDICULAR |
  SNAP_MASK_CENTER;

/**
 * Single authoritative OSnap mode metadata table shared across canvas overlays
 * and settings UI so mode ordering, labels, and bitmasks never drift.
 */
export const SNAP_MODE_DESCRIPTORS: readonly SnapModeDescriptor[] = [
  {
    id: 'endpoint',
    bit: SNAP_MASK_ENDPOINT,
    label: SNAP_KIND_LABELS.endpoint,
    symbol: SNAP_KIND_SYMBOLS.endpoint,
    group: 'geometry',
    description: '捕捉线段、多段线与圆弧的精确端点',
  },
  {
    id: 'midpoint',
    bit: SNAP_MASK_MIDPOINT,
    label: SNAP_KIND_LABELS.midpoint,
    symbol: SNAP_KIND_SYMBOLS.midpoint,
    group: 'geometry',
    description: '捕捉线段与圆弧的几何中点',
  },
  {
    id: 'intersection',
    bit: SNAP_MASK_INTERSECTION,
    label: SNAP_KIND_LABELS.intersection,
    symbol: SNAP_KIND_SYMBOLS.intersection,
    group: 'geometry',
    description: '捕捉两条图元线的精确交点',
  },
  {
    id: 'perpendicular',
    bit: SNAP_MASK_PERPENDICULAR,
    label: SNAP_KIND_LABELS.perpendicular,
    symbol: SNAP_KIND_SYMBOLS.perpendicular,
    group: 'geometry',
    description: '向目标线引垂足（测量首点自动带入或 Alt+点击）',
  },
  {
    id: 'center',
    bit: SNAP_MASK_CENTER,
    label: SNAP_KIND_LABELS.center,
    symbol: SNAP_KIND_SYMBOLS.center,
    group: 'curve',
    description: '捕捉圆与圆弧的圆心',
  },
  {
    id: 'quadrant',
    bit: SNAP_MASK_QUADRANT,
    label: SNAP_KIND_LABELS.quadrant,
    symbol: SNAP_KIND_SYMBOLS.quadrant,
    group: 'curve',
    description: '捕捉圆与圆弧的 0°/90°/180°/270° 象限点',
  },
  {
    id: 'nearest',
    bit: SNAP_MASK_NEAREST,
    label: SNAP_KIND_LABELS.nearest,
    symbol: SNAP_KIND_SYMBOLS.nearest,
    group: 'curve',
    description: '吸附任意线段边缘；密集图纸复核尺寸建议关闭',
  },
];

export const SNAP_MODE_GROUPS: ReadonlyArray<{
  id: SnapModeGroupId;
  label: string;
  modes: readonly SnapModeDescriptor[];
}> = [
  {
    id: 'geometry',
    label: '基础特征',
    modes: SNAP_MODE_DESCRIPTORS.filter((m) => m.group === 'geometry'),
  },
  {
    id: 'curve',
    label: '曲线与边缘',
    modes: SNAP_MODE_DESCRIPTORS.filter((m) => m.group === 'curve'),
  },
];

function readSemanticTokenFont(tokenName = '--font-sans'): string {
  if (typeof window === 'undefined' || typeof document === 'undefined') {
    return '';
  }
  return window.getComputedStyle(document.documentElement).getPropertyValue(tokenName).trim();
}

function readSemanticTokenPx(tokenName: string, fallback: number): number {
  if (typeof window === 'undefined' || typeof document === 'undefined') {
    return fallback;
  }
  const raw = window.getComputedStyle(document.documentElement).getPropertyValue(tokenName).trim();
  const parsed = Number.parseFloat(raw);
  return Number.isFinite(parsed) && parsed >= 0 ? parsed : fallback;
}

function traceReticlePath(
  ctx: CanvasRenderingContext2D,
  kind: SnapKindName,
  x: number,
  y: number,
  r = 6.5,
): void {
  ctx.beginPath();
  switch (kind) {
    case 'endpoint': {
      ctx.rect(x - r, y - r, r * 2, r * 2);
      break;
    }
    case 'midpoint': {
      ctx.moveTo(x, y - r - 0.5);
      ctx.lineTo(x + r + 0.5, y + r * 0.85);
      ctx.lineTo(x - r - 0.5, y + r * 0.85);
      ctx.closePath();
      break;
    }
    case 'center': {
      ctx.arc(x, y, r, 0, Math.PI * 2);
      break;
    }
    case 'quadrant': {
      ctx.moveTo(x, y - r - 0.5);
      ctx.lineTo(x + r + 0.5, y);
      ctx.lineTo(x, y + r + 0.5);
      ctx.lineTo(x - r - 0.5, y);
      ctx.closePath();
      break;
    }
    case 'intersection': {
      ctx.moveTo(x - r, y - r);
      ctx.lineTo(x + r, y + r);
      ctx.moveTo(x + r, y - r);
      ctx.lineTo(x - r, y + r);
      break;
    }
    case 'perpendicular': {
      // L-shaped perpendicular base plus inner right-angle square corner
      ctx.moveTo(x - r, y - r);
      ctx.lineTo(x - r, y + r);
      ctx.lineTo(x + r, y + r);
      ctx.moveTo(x - r, y);
      ctx.lineTo(x, y);
      ctx.lineTo(x, y + r);
      break;
    }
    case 'nearest': {
      // Hourglass / bowtie marker
      ctx.moveTo(x - r, y - r);
      ctx.lineTo(x + r, y - r);
      ctx.lineTo(x - r, y + r);
      ctx.lineTo(x + r, y + r);
      ctx.closePath();
      break;
    }
  }
}

function drawRoundedBox(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  w: number,
  h: number,
  radius: number,
): void {
  ctx.beginPath();
  if (typeof ctx.roundRect === 'function') {
    ctx.roundRect(x, y, w, h, radius);
  } else {
    ctx.rect(x, y, w, h);
  }
}

/**
 * Draws a crisp DPR-scaled 2D Canvas OSnap reticle (`■ △ ○ ◇ × ⊥ ⋈`) and
 * compact localized kind label badge at the snapped world point, strictly reading
 * theme colors and font stack from `foundation.css` semantic tokens.
 */
export function drawSnapReticle(
  canvas: HTMLCanvasElement,
  camera: CadCamera,
  hit: SnapQueryResult | null,
  basePointWorld: WorldCoords | null = null,
  showTooltip = true,
): boolean {
  const dpr = typeof window !== 'undefined' ? Math.max(1, window.devicePixelRatio || 1) : 1;
  const cssW = Math.max(1, Math.round(camera.viewportWidth));
  const cssH = Math.max(1, Math.round(camera.viewportHeight));
  const pxW = Math.round(cssW * dpr);
  const pxH = Math.round(cssH * dpr);

  if (canvas.width !== pxW) canvas.width = pxW;
  if (canvas.height !== pxH) canvas.height = pxH;

  const ctx = canvas.getContext('2d');
  if (!ctx) return false;

  ctx.save();
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  ctx.clearRect(0, 0, pxW, pxH);

  if (!hit && !basePointWorld) {
    ctx.restore();
    return false;
  }

  const markerColor =
    readSemanticTokenColor('--color-focus-accent-border') ||
    readSemanticTokenColor('--color-focus-accent') ||
    readSemanticTokenColor('--color-status-warning');
  const haloColor = readSemanticTokenColor('--color-background');
  const surfaceColor = readSemanticTokenColor('--color-surface-elevated');
  const borderColor = readSemanticTokenColor('--color-border');
  const textColor = readSemanticTokenColor('--color-foreground');
  const fontFamily = readSemanticTokenFont('--font-sans');
  const boxRadius = readSemanticTokenPx('--radius-sm', 6);

  ctx.scale(dpr, dpr);
  ctx.lineJoin = 'miter';
  ctx.miterLimit = 4;
  ctx.lineCap = 'square';

  // Pre-compute hover snap badge bounds (if any) so '基准' badge never overlaps a coinciding snap tooltip
  let snapBadgeRect: { x: number; y: number; w: number; h: number } | null = null;
  if (hit && showTooltip) {
    const [rawHitX, rawHitY] = camera.worldToScreen(hit.x, hit.y);
    const hitSx = Math.round(rawHitX) + 0.5;
    const hitSy = Math.round(rawHitY) + 0.5;
    const hitLabel = SNAP_KIND_LABELS[hit.kind];
    ctx.font = fontFamily ? `500 11px ${fontFamily}` : '500 11px';
    const hitTextW = ctx.measureText(hitLabel).width;
    const hitBoxW = Math.ceil(hitTextW + 12);
    const hitBoxH = 20;
    let hitBoxX = hitSx + 12;
    let hitBoxY = hitSy - hitBoxH - 10;
    if (hitBoxX + hitBoxW > cssW - 12) hitBoxX = hitSx - 12 - hitBoxW;
    if (hitBoxX < 12) hitBoxX = 12;
    if (hitBoxY < 12) hitBoxY = hitSy + 12;
    if (hitBoxY + hitBoxH > cssH - 12) hitBoxY = cssH - 12 - hitBoxH;
    snapBadgeRect = { x: hitBoxX, y: hitBoxY, w: hitBoxW, h: hitBoxH };
  }

  // Draw optional high-contrast reference base point anchor (used for perpendicular snap)
  if (basePointWorld) {
    const [rawBx, rawBy] = camera.worldToScreen(basePointWorld.x, basePointWorld.y);
    const bx = Math.round(rawBx) + 0.5;
    const by = Math.round(rawBy) + 0.5;
    const isBaseVisible = bx >= -8 && bx <= cssW + 8 && by >= -8 && by <= cssH + 8;
    ctx.save();

    // 0. Draw dashed perpendicular guide line BENEATH the haloed base-point crosshair & opaque '基准' pill badge
    if (hit && hit.kind === 'perpendicular') {
      const [sx, sy] = camera.worldToScreen(hit.x, hit.y);
      ctx.setLineDash([4, 3]);
      ctx.strokeStyle = markerColor;
      ctx.lineWidth = 1.25;
      ctx.globalAlpha = 0.82;
      ctx.beginPath();
      ctx.moveTo(bx, by);
      ctx.lineTo(sx, sy);
      ctx.stroke();
      ctx.setLineDash([]);
    }

    if (isBaseVisible) {
      // 1. Contrast halo so the base-point reticle never vanishes over dense geometry
      ctx.strokeStyle = haloColor;
      ctx.lineWidth = 3.5;
      ctx.globalAlpha = 0.92;
      ctx.beginPath();
      ctx.moveTo(bx - 6, by);
      ctx.lineTo(bx + 6, by);
      ctx.moveTo(bx, by - 6);
      ctx.lineTo(bx, by + 6);
      ctx.stroke();
      ctx.beginPath();
      ctx.arc(bx, by, 3, 0, Math.PI * 2);
      ctx.stroke();

      // 2. Crisp foreground amber crosshair + center ring
      ctx.strokeStyle = markerColor;
      ctx.lineWidth = 1.75;
      ctx.globalAlpha = 1;
      ctx.beginPath();
      ctx.moveTo(bx - 6, by);
      ctx.lineTo(bx + 6, by);
      ctx.moveTo(bx, by - 6);
      ctx.lineTo(bx, by + 6);
      ctx.stroke();
      ctx.beginPath();
      ctx.arc(bx, by, 3, 0, Math.PI * 2);
      ctx.stroke();

      // 3. Compact '基准' anchor pill badge (always visible while on-screen, avoids overlapping snap badge)
      const baseLabel = '基准';
      ctx.font = fontFamily ? `500 11px ${fontFamily}` : '500 11px';
      const baseTextW = ctx.measureText(baseLabel).width;
      const basePadX = 5;
      const baseBoxW = Math.ceil(baseTextW + basePadX * 2);
      const baseBoxH = 18;
      let baseBoxX = bx + 9;
      let baseBoxY = by + 8;
      if (baseBoxX + baseBoxW > cssW - 12) baseBoxX = bx - 9 - baseBoxW;
      if (baseBoxX < 12) baseBoxX = 12;
      if (baseBoxY + baseBoxH > cssH - 12) baseBoxY = by - 8 - baseBoxH;
      if (baseBoxY < 12) baseBoxY = 12;

      if (snapBadgeRect) {
        const overlaps =
          baseBoxX < snapBadgeRect.x + snapBadgeRect.w + 4 &&
          baseBoxX + baseBoxW + 4 > snapBadgeRect.x &&
          baseBoxY < snapBadgeRect.y + snapBadgeRect.h + 4 &&
          baseBoxY + baseBoxH + 4 > snapBadgeRect.y;
        if (overlaps) {
          const aboveY = snapBadgeRect.y - baseBoxH - 4;
          const belowY = snapBadgeRect.y + snapBadgeRect.h + 4;
          if (aboveY >= 12) {
            baseBoxY = aboveY;
          } else if (belowY + baseBoxH <= cssH - 12) {
            baseBoxY = belowY;
          }
        }
      }

      ctx.globalAlpha = 0.96;
      ctx.fillStyle = surfaceColor;
      drawRoundedBox(ctx, baseBoxX, baseBoxY, baseBoxW, baseBoxH, boxRadius);
      ctx.fill();
      ctx.lineWidth = 1;
      ctx.strokeStyle = borderColor;
      ctx.stroke();
      ctx.fillStyle = textColor;
      ctx.textAlign = 'left';
      ctx.textBaseline = 'middle';
      ctx.fillText(baseLabel, baseBoxX + basePadX, baseBoxY + baseBoxH * 0.5 + 0.5);
    }
    ctx.restore();
  }

  if (!hit) {
    ctx.restore();
    return false;
  }

  const [rawX, rawY] = camera.worldToScreen(hit.x, hit.y);
  const sx = Math.round(rawX) + 0.5;
  const sy = Math.round(rawY) + 0.5;

  // 1. Halo stroke for high contrast on dark, light, and gray drawings
  ctx.strokeStyle = haloColor;
  ctx.lineWidth = 4;
  ctx.globalAlpha = 0.88;
  traceReticlePath(ctx, hit.kind, sx, sy);
  ctx.stroke();

  // 2. Crisp foreground geometric marker
  ctx.strokeStyle = markerColor;
  ctx.lineWidth = 2;
  ctx.globalAlpha = 1;
  traceReticlePath(ctx, hit.kind, sx, sy);
  ctx.stroke();

  // Center point dot inside circular center marker
  if (hit.kind === 'center') {
    ctx.fillStyle = markerColor;
    ctx.beginPath();
    ctx.arc(sx, sy, 1.8, 0, Math.PI * 2);
    ctx.fill();
  }

  if (!showTooltip) {
    ctx.restore();
    return true;
  }

  // 3. Compact localized snap-kind badge clamped inside viewport
  const label = SNAP_KIND_LABELS[hit.kind];
  if (fontFamily) {
    ctx.font = `500 11px ${fontFamily}`;
  } else {
    ctx.font = '500 11px';
  }
  const textWidth = ctx.measureText(label).width;
  const padX = 6;
  const boxW = Math.ceil(textWidth + padX * 2);
  const boxH = 20;
  let boxX = sx + 12;
  let boxY = sy - boxH - 10;

  if (boxX + boxW > cssW - 12) {
    boxX = sx - 12 - boxW;
  }
  if (boxX < 12) {
    boxX = 12;
  }
  if (boxY < 12) {
    boxY = sy + 12;
  }
  if (boxY + boxH > cssH - 12) {
    boxY = cssH - 12 - boxH;
  }

  ctx.globalAlpha = 0.96;
  ctx.fillStyle = surfaceColor;
  drawRoundedBox(ctx, boxX, boxY, boxW, boxH, boxRadius);
  ctx.fill();

  ctx.lineWidth = 1;
  ctx.strokeStyle = borderColor;
  ctx.stroke();

  ctx.fillStyle = textColor;
  ctx.textAlign = 'left';
  ctx.textBaseline = 'middle';
  ctx.fillText(label, boxX + padX, boxY + boxH * 0.5 + 0.5);

  ctx.restore();
  return true;
}
