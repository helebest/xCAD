import {
  solveSimilarity2Pt,
  xcadInsunitsToMm,
  type XcfSceneHeadMeta,
} from 'xcad-wasm-worker';
import type { CadCamera } from './camera.js';
import type {
  CompareVramBudgetAssessment,
  DiffHotspot,
  DiffPalette,
  InitialAlignmentResult,
  SheetAlignmentTransform,
} from './types.js';

export const IDENTITY_SHEET_ALIGNMENT: Readonly<SheetAlignmentTransform> = Object.freeze({
  scale: 1,
  rotationRad: 0,
  translationWcs: [0, 0] as [number, number],
});

export const DEFAULT_DIFF_PALETTE: Readonly<DiffPalette> = Object.freeze({
  addedRgba: [0.18, 0.78, 0.44, 1.0] as [number, number, number, number],
  removedRgba: [0.92, 0.28, 0.30, 1.0] as [number, number, number, number],
  unchangedRgba: [0.56, 0.60, 0.66, 0.72] as [number, number, number, number],
});

export const HOTSPOT_GRID_SIZE = 64;
export const HOTSPOT_RENDER_SIZE = 512;

export function createIdentityAlignment(): SheetAlignmentTransform {
  return { scale: 1, rotationRad: 0, translationWcs: [0, 0] };
}

/**
 * Auto-alignment guard:
 * Applies `scale = u_B / u_A` ONLY when BOTH sheets are Model Space (`layoutKind === 0`, i.e. `!isPaper`)
 * and BOTH have explicit non-zero `$INSUNITS` (`1..=24`).
 * Otherwise initializes `s = 1, theta = 0, t = [0, 0]` and flags `requiresManualRegistration = true`.
 */
export function computeInitialSheetAlignment(
  baseHead: Pick<XcfSceneHeadMeta, 'layoutKind' | 'insUnits' | 'measurement'>,
  targetHead: Pick<XcfSceneHeadMeta, 'layoutKind' | 'insUnits' | 'measurement'>,
): InitialAlignmentResult {
  const baseIsPaper = baseHead.layoutKind !== 0;
  const targetIsPaper = targetHead.layoutKind !== 0;
  if (baseIsPaper || targetIsPaper) {
    return {
      alignment: createIdentityAlignment(),
      autoScaled: false,
      requiresManualRegistration: true,
      reason: 'paper-space',
    };
  }

  const baseExplicit = baseHead.insUnits >= 1 && baseHead.insUnits <= 24;
  const targetExplicit = targetHead.insUnits >= 1 && targetHead.insUnits <= 24;
  if (!baseExplicit || !targetExplicit) {
    return {
      alignment: createIdentityAlignment(),
      autoScaled: false,
      requiresManualRegistration: true,
      reason: 'unitless-or-unknown',
    };
  }

  const mmA = xcadInsunitsToMm(baseHead.insUnits, baseHead.measurement, null);
  const mmB = xcadInsunitsToMm(targetHead.insUnits, targetHead.measurement, null);
  const scale = mmA > 1e-12 && mmB > 1e-12 ? mmB / mmA : 1;
  return {
    alignment: { scale, rotationRad: 0, translationWcs: [0, 0] },
    autoScaled: true,
    requiresManualRegistration: false,
    reason: 'matched-model-insunits',
  };
}

/**
 * Solves 2D similarity mapping `(b1Wcs, b2Wcs) -> (a1Wcs, a2Wcs)` via `xcad-core` WASM `f64` solver.
 * Returns `null` on degenerate or non-finite inputs (`||delta|| <= 1e-9`).
 */
export function solveSimilarity2PtAlignment(
  a1Wcs: readonly [number, number],
  a2Wcs: readonly [number, number],
  b1Wcs: readonly [number, number],
  b2Wcs: readonly [number, number],
): SheetAlignmentTransform | null {
  const sol = solveSimilarity2Pt(a1Wcs, a2Wcs, b1Wcs, b2Wcs);
  if (!sol) return null;
  return {
    scale: sol.scale,
    rotationRad: sol.rotationRad,
    translationWcs: [sol.translationWcs[0], sol.translationWcs[1]],
  };
}

/** Maps a 2D WCS coordinate from Sheet B into Sheet A WCS coordinates via `T_align`. */
export function transformPointByAlignment(
  alignment: SheetAlignmentTransform,
  pBWcs: readonly [number, number],
): [number, number] {
  const c = Math.cos(alignment.rotationRad);
  const s = Math.sin(alignment.rotationRad);
  const rx = c * pBWcs[0] - s * pBWcs[1];
  const ry = s * pBWcs[0] + c * pBWcs[1];
  return [
    alignment.scale * rx + alignment.translationWcs[0],
    alignment.scale * ry + alignment.translationWcs[1],
  ];
}

/**
 * Composes two 2D similarity transforms `outer ∘ inner`:
 * maps `p -> outer(inner(p))` cleanly in CPU `f64` (used to rebase surviving overlay sheets
 * when `overlaySheets[0]` is removed or closed).
 */
export function composeAlignmentWorld(
  outer: SheetAlignmentTransform,
  inner: SheetAlignmentTransform,
): SheetAlignmentTransform {
  const mappedT = transformPointByAlignment(outer, inner.translationWcs);
  return {
    scale: outer.scale * inner.scale,
    rotationRad: outer.rotationRad + inner.rotationRad,
    translationWcs: mappedT,
  };
}

/**
 * Returns the closed-form inverse 2D similarity transform `T^{-1}` (mapping Sheet A WCS back
 * into Sheet B native WCS), or `null` if scale is degenerate (`|scale| <= 1e-18`).
 */
export function invertAlignmentTransform(
  alignment: SheetAlignmentTransform,
): SheetAlignmentTransform | null {
  const sAbs = Math.abs(alignment.scale);
  if (!Number.isFinite(alignment.scale) || sAbs <= 1e-18) {
    return null;
  }
  const invS = 1 / alignment.scale;
  const c = Math.cos(alignment.rotationRad);
  const s = Math.sin(alignment.rotationRad);
  const tx = alignment.translationWcs[0];
  const ty = alignment.translationWcs[1];
  return {
    scale: invS,
    rotationRad: -alignment.rotationRad,
    translationWcs: [-(c * tx + s * ty) * invS, -(-s * tx + c * ty) * invS],
  };
}

/**
 * Inverse maps a Sheet A WCS coordinate through `T_align^{-1}` into Sheet B native WCS coordinates,
 * scaling the snap aperture radius as `apertureA / max(|scale|, 1e-18)`.
 */
export function invertAlignmentWorld(
  alignment: SheetAlignmentTransform,
  pAWcs: readonly [number, number],
  apertureA = 0,
): { worldB: [number, number]; scaledAperture: number } | null {
  const sAbs = Math.abs(alignment.scale);
  if (!Number.isFinite(alignment.scale) || sAbs <= 1e-18) {
    return null;
  }
  const dx = pAWcs[0] - alignment.translationWcs[0];
  const dy = pAWcs[1] - alignment.translationWcs[1];
  const c = Math.cos(alignment.rotationRad);
  const s = Math.sin(alignment.rotationRad);
  const invS = 1 / alignment.scale;
  return {
    worldB: [(c * dx + s * dy) * invS, (-s * dx + c * dy) * invS],
    scaledAperture: apertureA / Math.max(sAbs, 1e-18),
  };
}

/**
 * Computes CPU `f64` RTE residual `delta_{kA} = s * R(theta) * O_k + t_wcs - O_A`
 * avoiding `f32` cancellation on geodetic coordinates `O_A, O_k in [-1e7, 1e7]^2`.
 */
export function computeRteResidualF64(
  alignment: SheetAlignmentTransform,
  originAF64: readonly [number, number],
  originKF64: readonly [number, number],
): [number, number] {
  const mappedOriginK = transformPointByAlignment(alignment, originKF64);
  return [mappedOriginK[0] - originAF64[0], mappedOriginK[1] - originAF64[1]];
}

/**
 * Computes column-major 3×3 `Float32` `u_rteToClip` matrix for an aligned Sheet `k`
 * by evaluating `M_{A->clip} * M_{k->A}` strictly in CPU `Float64` before casting to `Float32`.
 */
export function computeAlignedRteToClipMatrix3(
  baseCamera: CadCamera,
  originAF64: readonly [number, number],
  originKF64: readonly [number, number],
  alignment: SheetAlignmentTransform,
  out?: Float32Array,
): Float32Array {
  const m = out ?? new Float32Array(9);
  const sx = (2 * baseCamera.scale) / Math.max(1, baseCamera.viewportWidth);
  const sy = (2 * baseCamera.scale) / Math.max(1, baseCamera.viewportHeight);
  const relCx = baseCamera.centerX - originAF64[0];
  const relCy = baseCamera.centerY - originAF64[1];
  const camRot = baseCamera.rotationRad;
  const [deltaX, deltaY] = computeRteResidualF64(alignment, originAF64, originKF64);
  const tx0 = deltaX - relCx;
  const ty0 = deltaY - relCy;

  if (Math.abs(camRot) < 1e-12) {
    const c = Math.cos(alignment.rotationRad);
    const s = Math.sin(alignment.rotationRad);
    const sc = alignment.scale * c;
    const ss = alignment.scale * s;

    // Local RTE_k -> RTE_A -> NDC (camera unrotated):
    m[0] = sx * sc;
    m[1] = sy * ss;
    m[2] = 0;
    m[3] = -sx * ss;
    m[4] = sy * sc;
    m[5] = 0;
    m[6] = sx * tx0;
    m[7] = sy * ty0;
    m[8] = 1;
    return m;
  }

  // Compose baseCamera.rotationRad into M_{A->clip} * M_{k->A} strictly in Float64.
  const totalRot = alignment.rotationRad + camRot;
  const ct = Math.cos(totalRot);
  const st = Math.sin(totalRot);
  const sct = alignment.scale * ct;
  const sst = alignment.scale * st;
  const cc = Math.cos(camRot);
  const scam = Math.sin(camRot);
  const rotTx = tx0 * cc - ty0 * scam;
  const rotTy = tx0 * scam + ty0 * cc;

  m[0] = sx * sct;
  m[1] = sy * sst;
  m[2] = 0;
  m[3] = -sx * sst;
  m[4] = sy * sct;
  m[5] = 0;
  m[6] = sx * rotTx;
  m[7] = sy * rotTy;
  m[8] = 1;
  return m;
}

/**
 * Maps the main camera viewport's 4 WCS corners through `T_align^{-1}` into Sheet `k`'s
 * local RTE bounding box `[minX, minY, maxX, maxY]` for `MultiSceneTileScheduler`.
 */
export function mapCameraViewportToSheetRteRect(
  baseCamera: CadCamera,
  originKF64: readonly [number, number],
  alignment: SheetAlignmentTransform,
): [number, number, number, number] {
  const vw = baseCamera.viewportWidth;
  const vh = baseCamera.viewportHeight;
  const p0 = baseCamera.screenToWorld(0, 0);
  const p1 = baseCamera.screenToWorld(vw, 0);
  const p2 = baseCamera.screenToWorld(vw, vh);
  const p3 = baseCamera.screenToWorld(0, vh);
  const cornersA: ReadonlyArray<readonly [number, number]> = [
    [p0.x, p0.y],
    [p1.x, p1.y],
    [p2.x, p2.y],
    [p3.x, p3.y],
  ];
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  for (const ptA of cornersA) {
    const inv = invertAlignmentWorld(alignment, ptA);
    const ptB = inv ? inv.worldB : ptA;
    const rx = ptB[0] - originKF64[0];
    const ry = ptB[1] - originKF64[1];
    if (rx < minX) minX = rx;
    if (rx > maxX) maxX = rx;
    if (ry < minY) minY = ry;
    if (ry > maxY) maxY = ry;
  }
  return [minX, minY, maxX, maxY];
}

/**
 * Computes union WCS extents of Sheet A and `T_align`-transformed 4 corners of Sheet B,
 * applying a `max(span, 1.0)` zero-span guard for stable full-extent hotspot rendering.
 */
export function computeUnionExtentsWcs(
  baseExtentsWcs: readonly [number, number, number, number],
  targetExtentsWcs: readonly [number, number, number, number],
  alignment: SheetAlignmentTransform,
): [number, number, number, number] {
  let minX = Math.min(baseExtentsWcs[0], baseExtentsWcs[2]);
  let maxX = Math.max(baseExtentsWcs[0], baseExtentsWcs[2]);
  let minY = Math.min(baseExtentsWcs[1], baseExtentsWcs[3]);
  let maxY = Math.max(baseExtentsWcs[1], baseExtentsWcs[3]);

  const bCorners: ReadonlyArray<readonly [number, number]> = [
    [targetExtentsWcs[0], targetExtentsWcs[1]],
    [targetExtentsWcs[2], targetExtentsWcs[1]],
    [targetExtentsWcs[2], targetExtentsWcs[3]],
    [targetExtentsWcs[0], targetExtentsWcs[3]],
  ];
  for (const c of bCorners) {
    const mapped = transformPointByAlignment(alignment, c);
    if (Number.isFinite(mapped[0]) && Number.isFinite(mapped[1])) {
      if (mapped[0] < minX) minX = mapped[0];
      if (mapped[0] > maxX) maxX = mapped[0];
      if (mapped[1] < minY) minY = mapped[1];
      if (mapped[1] > maxY) maxY = mapped[1];
    }
  }

  if (!Number.isFinite(minX) || !Number.isFinite(maxX)) {
    minX = -0.5;
    maxX = 0.5;
  }
  if (!Number.isFinite(minY) || !Number.isFinite(maxY)) {
    minY = -0.5;
    maxY = 0.5;
  }

  const spanX = maxX - minX;
  const spanY = maxY - minY;
  if (spanX < 1.0) {
    const cx = 0.5 * (minX + maxX);
    minX = cx - 0.5;
    maxX = cx + 0.5;
  }
  if (spanY < 1.0) {
    const cy = 0.5 * (minY + maxY);
    minY = cy - 0.5;
    maxY = cy + 0.5;
  }
  return [minX, minY, maxX, maxY];
}

/**
 * Extracts 8-connected diff hotspot bounding boxes in WCS from the `64×64` RGBA8 max-reduced grid
 * (WebGL bottom-left origin: row `0` = `minY`, row `gridSize - 1` = `maxY`).
 * Channel convention: `R > 0` => added, `G > 0` => removed, `A > 0` => any diff.
 */
export function extractHotspotsFromGrid64(
  rgba: Uint8Array,
  unionExtentsWcs: readonly [number, number, number, number],
  gridSize = HOTSPOT_GRID_SIZE,
): DiffHotspot[] {
  const expectedLen = gridSize * gridSize * 4;
  if (rgba.byteLength < expectedLen || gridSize <= 0) return [];

  const [minX, minY, maxX, maxY] = unionExtentsWcs;
  const spanX = Math.max(1.0, maxX - minX);
  const spanY = Math.max(1.0, maxY - minY);
  const cellW = spanX / gridSize;
  const cellH = spanY / gridSize;

  const visited = new Uint8Array(gridSize * gridSize);
  const queue = new Int32Array(gridSize * gridSize);
  const hotspots: DiffHotspot[] = [];

  for (let y = 0; y < gridSize; y += 1) {
    for (let x = 0; x < gridSize; x += 1) {
      const idx = y * gridSize + x;
      if (visited[idx]) continue;
      const off = idx * 4;
      const isDiff = (rgba[off]! | rgba[off + 1]! | rgba[off + 3]!) > 16;
      if (!isDiff) continue;

      let head = 0;
      let tail = 0;
      queue[tail++] = idx;
      visited[idx] = 1;

      let cMinX = x;
      let cMaxX = x;
      let cMinY = y;
      let cMaxY = y;
      let cellCount = 0;
      let hasAdded = false;
      let hasRemoved = false;

      while (head < tail) {
        const cur = queue[head++]!;
        const cx = cur % gridSize;
        const cy = (cur - cx) / gridSize;
        const cOff = cur * 4;
        if (rgba[cOff]! > 16) hasAdded = true;
        if (rgba[cOff + 1]! > 16) hasRemoved = true;
        cellCount += 1;

        if (cx < cMinX) cMinX = cx;
        if (cx > cMaxX) cMaxX = cx;
        if (cy < cMinY) cMinY = cy;
        if (cy > cMaxY) cMaxY = cy;

        for (let dy = -1; dy <= 1; dy += 1) {
          const ny = cy + dy;
          if (ny < 0 || ny >= gridSize) continue;
          for (let dx = -1; dx <= 1; dx += 1) {
            if (dx === 0 && dy === 0) continue;
            const nx = cx + dx;
            if (nx < 0 || nx >= gridSize) continue;
            const nIdx = ny * gridSize + nx;
            if (visited[nIdx]) continue;
            const nOff = nIdx * 4;
            if ((rgba[nOff]! | rgba[nOff + 1]! | rgba[nOff + 3]!) > 16) {
              visited[nIdx] = 1;
              queue[tail++] = nIdx;
            }
          }
        }
      }

      const bMinX = minX + cMinX * cellW;
      const bMaxX = minX + (cMaxX + 1) * cellW;
      const bMinY = minY + cMinY * cellH;
      const bMaxY = minY + (cMaxY + 1) * cellH;
      const kind: DiffHotspot['kind'] =
        hasAdded && hasRemoved ? 'mixed' : hasAdded ? 'added' : 'removed';

      hotspots.push({
        id: hotspots.length + 1,
        bboxWcs: [bMinX, bMinY, bMaxX, bMaxY],
        centerWcs: [0.5 * (bMinX + bMaxX), 0.5 * (bMinY + bMaxY)],
        cellCount,
        kind,
      });
    }
  }

  // Deterministic top-to-bottom, left-to-right spatial order for predictable prev/next navigation.
  hotspots.sort((a, b) => {
    const dy = b.centerWcs[1] - a.centerWcs[1];
    if (Math.abs(dy) > cellH) return dy;
    return a.centerWcs[0] - b.centerWcs[0];
  });
  for (let i = 0; i < hotspots.length; i += 1) {
    hotspots[i]!.id = i + 1;
  }
  return hotspots;
}

export interface VramBudgetInput {
  cssWidth: number;
  cssHeight: number;
  dpr: number;
  mainFboBytes: number;
  msaaSamples?: number;
  glyphAtlasBytes: number;
  pinnedSceneBytes: number;
  candidateAdditionalSceneBytes?: number;
  includeHotspotFbo: boolean;
  budgetBytes: number;
}

/**
 * Upfront 4K VRAM budget guard (`main-fbo + compare-fbo + hotspot-fbo + glyph-atlas + pinnedScenes`):
 * - Scales `main-fbo` + `compare-fbo` per candidate DPR (`w * h * 4 * (msaaMult * 2 + 1) + 2 * w * h * 4`)
 * - Accounts for all 3 `512x512` hotspot RGBA8 textures + `DEPTH24_STENCIL8` + `64x64` + PBO (`512*512*16 + 32768`)
 * - If approaching/exceeding budget at `dpr > 1`, engages `1.0 DPR` compare-FBO fallback first.
 * - If still exceeding budget, returns `canAddSheet = false` with a graceful warning.
 */
export function evaluateCompareVramBudget(input: VramBudgetInput): CompareVramBudgetAssessment {
  const safeCssW = Math.max(1, Math.floor(input.cssWidth));
  const safeCssH = Math.max(1, Math.floor(input.cssHeight));
  const safeDpr = Math.max(1, input.dpr);
  const hotspotBytes = input.includeHotspotFbo
    ? HOTSPOT_RENDER_SIZE * HOTSPOT_RENDER_SIZE * 16 + 32768
    : 0;
  const nonFboFixedBytes =
    Math.max(0, input.glyphAtlasBytes) +
    Math.max(0, input.pinnedSceneBytes) +
    Math.max(0, input.candidateAdditionalSceneBytes ?? 0) +
    hotspotBytes;

  const fullW = Math.max(1, Math.round(safeCssW * safeDpr));
  const fullH = Math.max(1, Math.round(safeCssH * safeDpr));
  const msaaMult =
    input.msaaSamples !== undefined
      ? Math.max(1, Math.floor(input.msaaSamples))
      : Math.max(1, Math.round((Math.max(0, input.mainFboBytes) / Math.max(1, fullW * fullH * 4) - 1) / 2));

  const mainFboForSize = (w: number, h: number): number =>
    input.msaaSamples !== undefined
      ? w * h * 4 * (msaaMult * 2 + 1)
      : Math.max(0, input.mainFboBytes);

  const fullMainBytes = Math.max(Math.max(0, input.mainFboBytes), mainFboForSize(fullW, fullH));
  const fullCompareBytes = 2 * fullW * fullH * 4;
  const fullTotal = nonFboFixedBytes + fullMainBytes + fullCompareBytes;

  const softThreshold = Math.floor(input.budgetBytes * 0.9);
  if (fullTotal <= softThreshold) {
    return {
      estimatedTotalBytes: fullTotal,
      budgetBytes: input.budgetBytes,
      compareDprScale: safeDpr,
      dprFallbackApplied: false,
      canAddSheet: true,
      warning: null,
    };
  }

  // Engage 1.0 DPR compare-FBO fallback when high-DPR 4K viewport pushes near budget.
  const fallbackMainBytes =
    input.msaaSamples !== undefined
      ? safeCssW * safeCssH * 4 * (msaaMult * 2 + 1)
      : Math.max(0, input.mainFboBytes);
  const fallbackCompareBytes = 2 * safeCssW * safeCssH * 4;
  const fallbackTotal = nonFboFixedBytes + fallbackMainBytes + fallbackCompareBytes;
  const dprFallbackApplied = safeDpr > 1.0;

  if (fallbackTotal <= input.budgetBytes) {
    return {
      estimatedTotalBytes: fallbackTotal,
      budgetBytes: input.budgetBytes,
      compareDprScale: 1.0,
      dprFallbackApplied,
      canAddSheet: true,
      warning: dprFallbackApplied
        ? 'High-resolution VRAM guard active: compare buffer scaled to 1.0x DPR.'
        : null,
    };
  }

  return {
    estimatedTotalBytes: fallbackTotal,
    budgetBytes: input.budgetBytes,
    compareDprScale: 1.0,
    dprFallbackApplied,
    canAddSheet: false,
    warning: 'VRAM budget limit reached (512 MiB); cannot pin additional overlay sheet.',
  };
}
