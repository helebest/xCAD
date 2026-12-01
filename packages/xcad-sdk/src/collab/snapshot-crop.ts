import type { CadCamera } from '../camera.js';
import type { AnnotationItem } from '../markup/types.js';
import type { SnapshotUploadDto } from '../types.js';

export const PROBLEM_SNAPSHOT_WIDTH = 320;
export const PROBLEM_SNAPSHOT_HEIGHT = 240;
export const PROBLEM_SNAPSHOT_MAX_TILE_WAIT_MS = 300;

export interface ProblemSnapshotClientLike {
  isDisposed(): boolean;
  uploadSnapshot(docId: string, pngBlob: Blob): Promise<SnapshotUploadDto>;
  patchAnnotation(
    docId: string,
    annotationId: string,
    payload: { baseRev: number; patch: { snapshotHashHex: string | null } },
  ): Promise<AnnotationItem>;
}

export interface CaptureProblemSnapshotOptions {
  docId: string;
  annotationId: string;
  bboxWcs: readonly [number, number, number, number];
  waitForRegionTilesReady: (
    bboxWcs: readonly [number, number, number, number],
    maxWaitMs: number,
  ) => Promise<boolean>;
  renderCropPng: (width: number, height: number) => Promise<Blob | null>;
  client: ProblemSnapshotClientLike;
  getLiveBaseRev: () => number;
  maxTileWaitMs?: number;
  width?: number;
  height?: number;
  isCancelled?: () => boolean;
}

export interface CaptureProblemSnapshotResult {
  snapshot: SnapshotUploadDto;
  annotation: AnnotationItem;
}

/**
 * Crops a `320x240` PNG from the live WebGL2 canvas + optional 2D markup overlay canvas
 * centered on `bboxWcs` expanded by `35%`, preserving aspect ratio.
 */
export async function cropCanvasesForBboxToPng(
  webglCanvas: HTMLCanvasElement,
  overlayCanvas: HTMLCanvasElement | null,
  camera: CadCamera,
  bboxWcs: readonly [number, number, number, number],
  targetWidth = PROBLEM_SNAPSHOT_WIDTH,
  targetHeight = PROBLEM_SNAPSHOT_HEIGHT,
): Promise<Blob | null> {
  if (typeof document === 'undefined') return null;
  const srcW = webglCanvas.width;
  const srcH = webglCanvas.height;
  if (srcW <= 0 || srcH <= 0 || camera.viewportWidth <= 0 || camera.viewportHeight <= 0) {
    return null;
  }

  const dprX = srcW / camera.viewportWidth;
  const dprY = srcH / camera.viewportHeight;

  const minX = Math.min(bboxWcs[0], bboxWcs[2]);
  const maxX = Math.max(bboxWcs[0], bboxWcs[2]);
  const minY = Math.min(bboxWcs[1], bboxWcs[3]);
  const maxY = Math.max(bboxWcs[1], bboxWcs[3]);

  // Reject completely offscreen annotations before applying +35% padding / minCropPx / 4:3 expansion.
  const rawTL = camera.worldToScreen(minX, maxY);
  const rawBR = camera.worldToScreen(maxX, minY);
  const rawMinX = Math.min(rawTL[0], rawBR[0]) * dprX;
  const rawMaxX = Math.max(rawTL[0], rawBR[0]) * dprX;
  const rawMinY = Math.min(rawTL[1], rawBR[1]) * dprY;
  const rawMaxY = Math.max(rawTL[1], rawBR[1]) * dprY;
  if (rawMaxX <= 0 || rawMinX >= srcW || rawMaxY <= 0 || rawMinY >= srcH) {
    return null;
  }

  const spanX = Math.max(1e-4, maxX - minX);
  const spanY = Math.max(1e-4, maxY - minY);
  const padX = spanX * 0.35;
  const padY = spanY * 0.35;

  const pTL = camera.worldToScreen(minX - padX, maxY + padY);
  const pBR = camera.worldToScreen(maxX + padX, minY - padY);

  let sx = Math.min(pTL[0], pBR[0]) * dprX;
  let sy = Math.min(pTL[1], pBR[1]) * dprY;
  let sw = Math.abs(pBR[0] - pTL[0]) * dprX;
  let sh = Math.abs(pBR[1] - pTL[1]) * dprY;

  const minCropPx = 64 * Math.max(1, dprX);
  if (sw < minCropPx) {
    const cx = sx + sw * 0.5;
    sw = minCropPx;
    sx = cx - sw * 0.5;
  }
  if (sh < minCropPx) {
    const cy = sy + sh * 0.5;
    sh = minCropPx;
    sy = cy - sh * 0.5;
  }

  // Adjust crop rect to match target 4:3 aspect ratio without distorting geometry
  const targetAspect = targetWidth / targetHeight;
  const curAspect = sw / Math.max(1, sh);
  if (curAspect < targetAspect) {
    const nextW = sh * targetAspect;
    sx -= (nextW - sw) * 0.5;
    sw = nextW;
  } else if (curAspect > targetAspect) {
    const nextH = sw / targetAspect;
    sy -= (nextH - sh) * 0.5;
    sh = nextH;
  }

  // Intersect ideal crop rect with source canvas bounds without stretching or edge-snapping
  const ix0 = Math.max(0, sx);
  const iy0 = Math.max(0, sy);
  const ix1 = Math.min(srcW, sx + sw);
  const iy1 = Math.min(srcH, sy + sh);
  const iw = ix1 - ix0;
  const ih = iy1 - iy0;
  if (iw <= 0 || ih <= 0 || sw <= 0 || sh <= 0) {
    return null;
  }

  const dx = ((ix0 - sx) / sw) * targetWidth;
  const dy = ((iy0 - sy) / sh) * targetHeight;
  const dw = (iw / sw) * targetWidth;
  const dh = (ih / sh) * targetHeight;

  const outCanvas = document.createElement('canvas');
  outCanvas.width = targetWidth;
  outCanvas.height = targetHeight;
  const ctx = outCanvas.getContext('2d');
  if (!ctx) return null;

  ctx.clearRect(0, 0, targetWidth, targetHeight);
  ctx.drawImage(webglCanvas, ix0, iy0, iw, ih, dx, dy, dw, dh);
  if (overlayCanvas && overlayCanvas.width > 0 && overlayCanvas.height > 0) {
    const ovScaleX = overlayCanvas.width / srcW;
    const ovScaleY = overlayCanvas.height / srcH;
    ctx.drawImage(
      overlayCanvas,
      ix0 * ovScaleX,
      iy0 * ovScaleY,
      iw * ovScaleX,
      ih * ovScaleY,
      dx,
      dy,
      dw,
      dh,
    );
  }

  return new Promise<Blob | null>((resolve) => {
    if (typeof outCanvas.toBlob === 'function') {
      outCanvas.toBlob((blob) => resolve(blob), 'image/png');
    } else {
      resolve(null);
    }
  });
}

/**
 * Progressive-tile-aware `vol=3` problem snapshot workflow:
 * 1. Waits non-blockingly up to `300 ms` if `ProgressiveLod0` tiles intersecting `bbox + 35%` are mounting.
 * 2. Renders & crops `320x240` PNG and uploads to `POST /api/v1/drawings/{doc_id}/snapshots`.
 * 3. Binds `snapshotHashHex` via independent `snapshot` field-group `PATCH` (`baseRev`-safe, zero interference with live Grip drags).
 */
export async function captureAnnotationProblemSnapshot(
  options: CaptureProblemSnapshotOptions,
): Promise<CaptureProblemSnapshotResult | null> {
  if (options.client.isDisposed() || options.isCancelled?.()) return null;

  const maxWaitMs = options.maxTileWaitMs ?? PROBLEM_SNAPSHOT_MAX_TILE_WAIT_MS;
  try {
    await options.waitForRegionTilesReady(options.bboxWcs, maxWaitMs);
  } catch {
    // Non-blocking: proceed with current LOD0 frame if tile check fails.
  }

  if (options.client.isDisposed() || options.isCancelled?.()) return null;

  const width = options.width ?? PROBLEM_SNAPSHOT_WIDTH;
  const height = options.height ?? PROBLEM_SNAPSHOT_HEIGHT;
  const pngBlob = await options.renderCropPng(width, height);
  if (!pngBlob || pngBlob.size === 0 || options.client.isDisposed() || options.isCancelled?.()) {
    return null;
  }

  const snapshot = await options.client.uploadSnapshot(options.docId, pngBlob);
  if (options.client.isDisposed() || options.isCancelled?.()) return null;

  const liveBaseRev = Math.max(1, options.getLiveBaseRev());
  const annotation = await options.client.patchAnnotation(options.docId, options.annotationId, {
    baseRev: liveBaseRev,
    patch: { snapshotHashHex: snapshot.snapshotHashHex },
  });
  return { snapshot, annotation };
}
