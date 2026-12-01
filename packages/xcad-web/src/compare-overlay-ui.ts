import {
  transformPointByAlignment,
  type CadCamera,
  type DiffPalette,
  type SheetAlignmentTransform,
} from '@xcad/sdk';
import { readSemanticTokenColor } from './search-highlight';

export type RegistrationStep = 'A1' | 'A2' | 'B1' | 'B2';

export interface RegistrationWizardState {
  active: boolean;
  targetSceneKey: string;
  step: RegistrationStep;
  a1Wcs: [number, number] | null;
  a2Wcs: [number, number] | null;
  b1Wcs: [number, number] | null;
  b2Wcs: [number, number] | null;
  error: string | null;
}

export interface CompareSheetOption {
  sceneKey: string;
  docId: string;
  layoutId: string;
  label: string;
  isPaper: boolean;
}

export const SHEET_TINT_TOKENS = [
  '--color-sheet-tint-1',
  '--color-sheet-tint-2',
  '--color-sheet-tint-3',
  '--color-sheet-tint-4',
] as const;

export const SHEET_TINT_BG_CLASSES = [
  'bg-sheet-tint-1',
  'bg-sheet-tint-2',
  'bg-sheet-tint-3',
  'bg-sheet-tint-4',
] as const;

const FALLBACK_DIFF_PALETTE: Readonly<DiffPalette> = {
  addedRgba: [0.29, 0.87, 0.5, 1.0],
  removedRgba: [0.97, 0.44, 0.44, 1.0],
  unchangedRgba: [0.55, 0.58, 0.65, 0.72],
};

const FALLBACK_SHEET_TINTS: readonly [number, number, number][] = [
  [0.22, 0.74, 0.97],
  [0.98, 0.75, 0.14],
  [0.75, 0.52, 0.99],
  [0.18, 0.83, 0.75],
];

let probeCanvas: HTMLCanvasElement | null = null;

function parseCssColorStringToRgb01(raw: string): [number, number, number] | null {
  const s = raw.trim();
  if (!s) return null;

  // Browser canvas 2D resolution handles hex, functional notation, and light-dark() natively.
  if (typeof document !== 'undefined') {
    try {
      if (!probeCanvas) {
        probeCanvas = document.createElement('canvas');
        probeCanvas.width = 1;
        probeCanvas.height = 1;
      }
      const ctx = probeCanvas.getContext('2d', { willReadFrequently: true });
      if (ctx) {
        ctx.clearRect(0, 0, 1, 1);
        ctx.fillStyle = s;
        ctx.fillRect(0, 0, 1, 1);
        const px = ctx.getImageData(0, 0, 1, 1).data;
        if (px[3]! > 0) {
          return [px[0]! / 255, px[1]! / 255, px[2]! / 255];
        }
      }
    } catch {
      // Fallback to string parser in happy-dom or headless contexts.
    }
  }

  if (s.startsWith('#') && (s.length === 7 || s.length === 9)) {
    const r = Number.parseInt(s.slice(1, 3), 16);
    const g = Number.parseInt(s.slice(3, 5), 16);
    const b = Number.parseInt(s.slice(5, 7), 16);
    if (Number.isFinite(r) && Number.isFinite(g) && Number.isFinite(b)) {
      return [r / 255, g / 255, b / 255];
    }
  }
  return null;
}

export function resolveCssTokenToRgba01(
  tokenName: string,
  alpha: number,
  fallbackRgb: readonly [number, number, number],
): [number, number, number, number] {
  const raw = readSemanticTokenColor(tokenName);
  const parsed = parseCssColorStringToRgb01(raw);
  const rgb = parsed ?? fallbackRgb;
  return [rgb[0], rgb[1], rgb[2], alpha];
}

export function resolveThemeDiffPalette(): DiffPalette {
  return {
    addedRgba: resolveCssTokenToRgba01(
      '--color-diff-added',
      1.0,
      [
        FALLBACK_DIFF_PALETTE.addedRgba[0],
        FALLBACK_DIFF_PALETTE.addedRgba[1],
        FALLBACK_DIFF_PALETTE.addedRgba[2],
      ],
    ),
    removedRgba: resolveCssTokenToRgba01(
      '--color-diff-removed',
      1.0,
      [
        FALLBACK_DIFF_PALETTE.removedRgba[0],
        FALLBACK_DIFF_PALETTE.removedRgba[1],
        FALLBACK_DIFF_PALETTE.removedRgba[2],
      ],
    ),
    unchangedRgba: resolveCssTokenToRgba01(
      '--color-diff-unchanged',
      0.72,
      [
        FALLBACK_DIFF_PALETTE.unchangedRgba[0],
        FALLBACK_DIFF_PALETTE.unchangedRgba[1],
        FALLBACK_DIFF_PALETTE.unchangedRgba[2],
      ],
    ),
  };
}

export function resolveSheetTintRgba(
  slotIndex: number,
  tintEnabled: boolean,
): [number, number, number, number] {
  const safeIdx = ((Math.trunc(slotIndex) % 4) + 4) % 4;
  const token = SHEET_TINT_TOKENS[safeIdx]!;
  const fallback = FALLBACK_SHEET_TINTS[safeIdx]!;
  const rgb = resolveCssTokenToRgba01(token, 1.0, fallback);
  return [rgb[0], rgb[1], rgb[2], tintEnabled ? 1.0 : 0.0];
}

function readSemanticTokenFont(tokenName = '--font-mono'): string {
  if (typeof window === 'undefined' || typeof document === 'undefined') {
    return '';
  }
  return window.getComputedStyle(document.documentElement).getPropertyValue(tokenName).trim();
}

function drawAnchorBadge(
  ctx: CanvasRenderingContext2D,
  sx: number,
  sy: number,
  label: string,
  color: string,
  haloColor: string,
  surfaceColor: string,
  borderColor: string,
  textColor: string,
  fontFamily: string,
): void {
  const r = 6;
  ctx.strokeStyle = haloColor;
  ctx.lineWidth = 4;
  ctx.globalAlpha = 0.85;
  ctx.beginPath();
  ctx.arc(sx, sy, r, 0, Math.PI * 2);
  ctx.stroke();

  ctx.strokeStyle = color;
  ctx.lineWidth = 2;
  ctx.globalAlpha = 1;
  ctx.beginPath();
  ctx.arc(sx, sy, r, 0, Math.PI * 2);
  ctx.stroke();

  ctx.beginPath();
  ctx.moveTo(sx - 9, sy);
  ctx.lineTo(sx + 9, sy);
  ctx.moveTo(sx, sy - 9);
  ctx.lineTo(sx, sy + 9);
  ctx.stroke();

  if (fontFamily) {
    ctx.font = `500 11px ${fontFamily}`;
  }
  const tw = ctx.measureText(label).width;
  const bw = Math.ceil(tw + 10);
  const bh = 18;
  const bx = sx + 10;
  const by = sy - bh - 6;

  ctx.fillStyle = surfaceColor;
  ctx.globalAlpha = 0.96;
  ctx.beginPath();
  if (typeof ctx.roundRect === 'function') {
    ctx.roundRect(bx, by, bw, bh, 4);
  } else {
    ctx.rect(bx, by, bw, bh);
  }
  ctx.fill();

  ctx.strokeStyle = borderColor;
  ctx.lineWidth = 1;
  ctx.stroke();

  ctx.fillStyle = textColor;
  ctx.textAlign = 'left';
  ctx.textBaseline = 'middle';
  ctx.fillText(label, bx + 5, by + bh * 0.5);
}

/**
 * Draws crisp DPR-scaled `A1 / A2 / B1 / B2` 2-point registration anchors and baselines
 * onto a 2D HUD overlay canvas strictly reading semantic CSS tokens from `:root`.
 */
export function drawRegistrationAnchors(
  canvas: HTMLCanvasElement,
  camera: CadCamera,
  wizard: RegistrationWizardState | null,
  targetAlignment: SheetAlignmentTransform,
): number {
  const dpr = typeof window !== 'undefined' ? Math.max(1, window.devicePixelRatio || 1) : 1;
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

  if (!wizard || !wizard.active) {
    ctx.restore();
    return 0;
  }

  const colorA = readSemanticTokenColor('--color-sheet-tint-1');
  const colorB = readSemanticTokenColor('--color-sheet-tint-2');
  const haloColor = readSemanticTokenColor('--color-background');
  const surfaceColor = readSemanticTokenColor('--color-surface-elevated');
  const borderColor = readSemanticTokenColor('--color-border');
  const textColor = readSemanticTokenColor('--color-foreground');
  const fontFamily = readSemanticTokenFont('--font-mono');

  ctx.scale(dpr, dpr);
  ctx.lineJoin = 'round';
  ctx.lineCap = 'round';

  let drawn = 0;

  const a1Screen = wizard.a1Wcs ? camera.worldToScreen(wizard.a1Wcs[0], wizard.a1Wcs[1]) : null;
  const a2Screen = wizard.a2Wcs ? camera.worldToScreen(wizard.a2Wcs[0], wizard.a2Wcs[1]) : null;

  if (a1Screen && a2Screen) {
    ctx.setLineDash([5, 3]);
    ctx.strokeStyle = colorA;
    ctx.lineWidth = 1.6;
    ctx.globalAlpha = 0.85;
    ctx.beginPath();
    ctx.moveTo(a1Screen[0], a1Screen[1]);
    ctx.lineTo(a2Screen[0], a2Screen[1]);
    ctx.stroke();
    ctx.setLineDash([]);
  }

  if (a1Screen) {
    drawAnchorBadge(
      ctx,
      a1Screen[0],
      a1Screen[1],
      'A1',
      colorA,
      haloColor,
      surfaceColor,
      borderColor,
      textColor,
      fontFamily,
    );
    drawn += 1;
  }
  if (a2Screen) {
    drawAnchorBadge(
      ctx,
      a2Screen[0],
      a2Screen[1],
      'A2',
      colorA,
      haloColor,
      surfaceColor,
      borderColor,
      textColor,
      fontFamily,
    );
    drawn += 1;
  }

  const b1Aligned = wizard.b1Wcs
    ? transformPointByAlignment(targetAlignment, wizard.b1Wcs)
    : null;
  const b2Aligned = wizard.b2Wcs
    ? transformPointByAlignment(targetAlignment, wizard.b2Wcs)
    : null;
  const b1Screen = b1Aligned ? camera.worldToScreen(b1Aligned[0], b1Aligned[1]) : null;
  const b2Screen = b2Aligned ? camera.worldToScreen(b2Aligned[0], b2Aligned[1]) : null;

  if (b1Screen && b2Screen) {
    ctx.setLineDash([5, 3]);
    ctx.strokeStyle = colorB;
    ctx.lineWidth = 1.6;
    ctx.globalAlpha = 0.85;
    ctx.beginPath();
    ctx.moveTo(b1Screen[0], b1Screen[1]);
    ctx.lineTo(b2Screen[0], b2Screen[1]);
    ctx.stroke();
    ctx.setLineDash([]);
  }

  if (b1Screen) {
    drawAnchorBadge(
      ctx,
      b1Screen[0],
      b1Screen[1],
      'B1',
      colorB,
      haloColor,
      surfaceColor,
      borderColor,
      textColor,
      fontFamily,
    );
    drawn += 1;
  }
  if (b2Screen) {
    drawAnchorBadge(
      ctx,
      b2Screen[0],
      b2Screen[1],
      'B2',
      colorB,
      haloColor,
      surfaceColor,
      borderColor,
      textColor,
      fontFamily,
    );
    drawn += 1;
  }

  ctx.restore();
  return drawn;
}
