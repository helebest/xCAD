import type { CadCamera, TextSearchMatch, XcfCharBox } from '@xcad/sdk';

export type ScreenQuad = [
  [number, number],
  [number, number],
  [number, number],
  [number, number],
];

/**
 * Reads a semantic CSS token from `:root` so 2D canvas overlays strictly follow
 * `foundation.css` themes without any hardcoded color literals.
 */
export function readSemanticTokenColor(tokenName = '--color-accent'): string {
  if (typeof window === 'undefined' || typeof document === 'undefined') {
    return 'currentColor';
  }
  const value = window.getComputedStyle(document.documentElement).getPropertyValue(tokenName).trim();
  return value || 'currentColor';
}

/**
 * Projects a `CHR0` oriented parallelogram `(originRte, advU, heightV)` into CSS screen-space
 * coordinates `[p0, p1, p2, p3]` using the active `CadCamera` (`Float64` RTE->WCS->Screen).
 */
export function projectCharBoxParallelogram(box: XcfCharBox, camera: CadCamera): ScreenQuad {
  const ox = camera.originX + box.originRte[0];
  const oy = camera.originY + box.originRte[1];
  const ux = box.advU[0];
  const uy = box.advU[1];
  const vx = box.heightV[0];
  const vy = box.heightV[1];

  const p0 = camera.worldToScreen(ox, oy);
  const p1 = camera.worldToScreen(ox + ux, oy + uy);
  const p2 = camera.worldToScreen(ox + ux + vx, oy + uy + vy);
  const p3 = camera.worldToScreen(ox + vx, oy + vy);
  return [p0, p1, p2, p3];
}

/**
 * Computes the RTE bounding box `[minX, minY, maxX, maxY]` tightly enclosing all
 * oriented `CHR0` parallelograms of a match (falls back to `match.runBboxRte`).
 */
export function computeMatchFocusRteBbox(
  match: TextSearchMatch,
): [number, number, number, number] {
  if (!match.charBoxes || match.charBoxes.length === 0) {
    return match.runBboxRte;
  }
  let minX = Number.POSITIVE_INFINITY;
  let minY = Number.POSITIVE_INFINITY;
  let maxX = Number.NEGATIVE_INFINITY;
  let maxY = Number.NEGATIVE_INFINITY;

  for (const box of match.charBoxes) {
    const x0 = box.originRte[0];
    const y0 = box.originRte[1];
    const ux = box.advU[0];
    const uy = box.advU[1];
    const vx = box.heightV[0];
    const vy = box.heightV[1];
    const xs = [x0, x0 + ux, x0 + ux + vx, x0 + vx];
    const ys = [y0, y0 + uy, y0 + uy + vy, y0 + vy];
    for (let i = 0; i < 4; i += 1) {
      if (xs[i]! < minX) minX = xs[i]!;
      if (xs[i]! > maxX) maxX = xs[i]!;
      if (ys[i]! < minY) minY = ys[i]!;
      if (ys[i]! > maxY) maxY = ys[i]!;
    }
  }

  if (!Number.isFinite(minX) || !Number.isFinite(minY)) {
    return match.runBboxRte;
  }
  return [minX, minY, maxX, maxY];
}

/**
 * Draws oriented `CHR0` parallelogram highlight boxes for the active search match
 * onto a 2D overlay `<canvas>` using `--color-accent`.
 */
export function drawSearchHighlights(
  canvas: HTMLCanvasElement,
  camera: CadCamera,
  activeMatch: TextSearchMatch | null,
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

  if (!activeMatch) {
    ctx.restore();
    return 0;
  }

  const accent = readSemanticTokenColor('--color-accent');
  ctx.scale(dpr, dpr);
  ctx.strokeStyle = accent;
  ctx.fillStyle = accent;
  ctx.lineWidth = 2;
  ctx.lineJoin = 'round';

  let drawn = 0;
  const boxes = activeMatch.charBoxes;
  if (boxes && boxes.length > 0) {
    for (const box of boxes) {
      const [p0, p1, p2, p3] = projectCharBoxParallelogram(box, camera);
      ctx.beginPath();
      ctx.moveTo(p0[0], p0[1]);
      ctx.lineTo(p1[0], p1[1]);
      ctx.lineTo(p2[0], p2[1]);
      ctx.lineTo(p3[0], p3[1]);
      ctx.closePath();

      ctx.globalAlpha = 0.2;
      ctx.fill();
      ctx.globalAlpha = 0.92;
      ctx.stroke();
      drawn += 1;
    }
  } else {
    const [minX, minY, maxX, maxY] = activeMatch.runBboxRte;
    const p0 = camera.worldToScreen(camera.originX + minX, camera.originY + minY);
    const p2 = camera.worldToScreen(camera.originX + maxX, camera.originY + maxY);
    const x = Math.min(p0[0], p2[0]);
    const y = Math.min(p0[1], p2[1]);
    const w = Math.max(4, Math.abs(p2[0] - p0[0]));
    const h = Math.max(4, Math.abs(p2[1] - p0[1]));
    ctx.globalAlpha = 0.2;
    ctx.fillRect(x, y, w, h);
    ctx.globalAlpha = 0.92;
    ctx.strokeRect(x, y, w, h);
    drawn = 1;
  }

  ctx.restore();
  return drawn;
}
