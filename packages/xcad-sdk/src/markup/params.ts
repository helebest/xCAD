import {
  STAMP_PRESET_CODE,
  type MarkupKind,
  type MarkupReviewRegionShape,
  type MarkupTextBorderStyle,
  type StampPresetId,
} from './types.js';

export interface BuildMarkupParamsOptions {
  /** Approximate world units per ~12px UI scale (used to lock chord length, arrow size, stamp radius). */
  worldUnitScale: number;
  bordered?: boolean;
  stampPreset?: StampPresetId;
  stampRotationRad?: number;
  /** Explicit WCS chord length for revision clouds (overrides `worldUnitScale * 1.4`). */
  chordLen?: number;
  /** Open (`false`, encoded via negative chord length or shape code `3`) vs closed (`true`, default) cloud. */
  closed?: boolean;
  /** Extended v2 review region shape for `rev-cloud-leader`. */
  regionShape?: MarkupReviewRegionShape;
  /** Callout text box border style for v2 `rev-cloud-leader`. */
  borderStyle?: MarkupTextBorderStyle;
  /** Explicit WCS text box bounds `[minX, minY, maxX, maxY]` for v2 `rev-cloud-leader` 4-edge nearest-boundary leader. */
  textBoxWcs?: readonly [number, number, number, number];
}

export const REVIEW_REGION_SHAPE_CODE = {
  'rect-cloud': 1,
  'freehand-cloud-closed': 2,
  'freehand-cloud-open': 3,
  rect: 4,
  ellipse: 5,
  circle: 6,
} as const;

export const TEXT_BORDER_STYLE_CODE: Readonly<Record<MarkupTextBorderStyle, number>> = {
  'all-border': 0,
  'bottom-border': 1,
  'no-border': 2,
};

/**
 * Dynamic WCS text height invariant: `targetPx / max(1e-6, cameraScale)`.
 * Prevents text overflow or visual drift across mm-scale vs m-scale drawings on zoom & reload.
 */
export function computeDynamicWorldTextHeight(cameraScale: number, targetPx = 18): number {
  const safeScale = Number.isFinite(cameraScale) && cameraScale > 1e-6 ? cameraScale : 1e-6;
  const safeTarget = Number.isFinite(targetPx) && targetPx > 0 ? targetPx : 18;
  return safeTarget / safeScale;
}

/**
 * Dynamic WCS revision cloud chord length invariant: `chordPx / max(1e-6, cameraScale)`
 * (`28px` for freehand cloud, `32px` for rectangular cloud).
 */
export function computeDynamicCloudChordLen(cameraScale: number, chordPx = 28): number {
  const safeScale = Number.isFinite(cameraScale) && cameraScale > 1e-6 ? cameraScale : 1e-6;
  const safeChord = Number.isFinite(chordPx) && chordPx > 0 ? chordPx : 28;
  return safeChord / safeScale;
}

/** Returns true when `params` uses the extended even-length v2 `rev-cloud-leader` encoding (`>= 12` floats). */
export function isReviewLeaderV2Params(params: readonly number[]): boolean {
  return params.length >= 12 && params.length % 2 === 0;
}

/**
 * Derives the first actual Layout World coordinate pair `[x, y]` for a given `MarkupKind`,
 * skipping leading scalar header values (`chord_len`, `arrow_size`, `shoulder_len`, `width`, `rdp_eps`).
 */
export function deriveDefaultAnchorWcs(
  kind: MarkupKind,
  params: readonly number[],
): [number, number] {
  let offset = 0;
  switch (kind) {
    case 'rev-cloud-rect':
    case 'rev-cloud-poly':
    case 'arrow':
    case 'highlighter':
    case 'freehand':
      offset = 1;
      break;
    case 'leader-arrow':
    case 'leader-ortho':
      offset = 2;
      break;
    case 'rev-cloud-leader':
      if (isReviewLeaderV2Params(params)) {
        offset = 8;
      } else {
        offset = params.length >= 11 ? 5 : 3;
      }
      break;
    default:
      offset = 0;
      break;
  }
  const x = params[offset];
  const y = params[offset + 1];
  return [
    typeof x === 'number' && Number.isFinite(x) ? x : 0,
    typeof y === 'number' && Number.isFinite(y) ? y : 0,
  ];
}

/**
 * Constructs canonical Layout World `params` matching `xcad_core::markup` for all 17 `MarkupKind`s.
 */
export function buildMarkupParams(
  kind: MarkupKind,
  points: ReadonlyArray<readonly [number, number]>,
  options: BuildMarkupParamsOptions,
): number[] {
  const s = Math.max(1e-4, Math.abs(options.worldUnitScale) || 1);
  const p0: readonly [number, number] = points[0] ?? [0, 0];
  const p1: readonly [number, number] = points[1] ?? [p0[0] + s * 6, p0[1] + s * 3];

  switch (kind) {
    case 'text': {
      const x1 = points.length >= 2 ? p1[0] : p0[0] + s * 8;
      const y1 = points.length >= 2 ? p1[1] : p0[1] + s * 3;
      return [p0[0], p0[1], x1, y1, 0];
    }
    case 'leader-arrow': {
      const arrowSize = s * 1.1;
      const shoulderLen = s * 3.2;
      const pts = points.length >= 2 ? points : [p0, p1];
      const flat: number[] = [arrowSize, shoulderLen];
      for (const pt of pts) flat.push(pt[0], pt[1]);
      return flat;
    }
    case 'leader-ortho': {
      const arrowSize = s * 1.1;
      const shoulderLen = s * 3.2;
      return [arrowSize, shoulderLen, p0[0], p0[1], p1[0], p1[1]];
    }
    case 'rev-cloud-rect': {
      const chordLen = Math.max(1e-4, Math.abs(options.chordLen ?? s * 1.4));
      return [chordLen, p0[0], p0[1], p1[0], p1[1]];
    }
    case 'rev-cloud-poly': {
      const chordLen = Math.max(1e-4, Math.abs(options.chordLen ?? s * 1.4));
      const isClosed = options.closed !== false;
      if (!isClosed) {
        const pts = points.length >= 2 ? points : [p0, p1];
        const flat: number[] = [-chordLen];
        for (const pt of pts) flat.push(pt[0], pt[1]);
        return flat;
      }
      const pts =
        points.length >= 3
          ? points
          : [p0, [p1[0], p0[1]] as const, p1];
      const flat: number[] = [chordLen];
      for (const pt of pts) flat.push(pt[0], pt[1]);
      return flat;
    }
    case 'rev-cloud-leader': {
      const chordLen = Math.max(1e-4, Math.abs(options.chordLen ?? s * 1.4));
      const arrowSize = s * 1.1;
      if (options.regionShape || options.textBoxWcs) {
        const shape = options.regionShape ?? 'rect-cloud';
        const borderCode = TEXT_BORDER_STYLE_CODE[options.borderStyle ?? 'all-border'];
        const isClosed = options.closed !== false;
        let shapeCode: number;
        let regionCoords: number[];
        let fallbackLand: readonly [number, number];

        if (shape === 'freehand-cloud') {
          shapeCode = isClosed
            ? REVIEW_REGION_SHAPE_CODE['freehand-cloud-closed']
            : REVIEW_REGION_SHAPE_CODE['freehand-cloud-open'];
          const regionPts =
            options.textBoxWcs
              ? points
              : points.length >= (isClosed ? 4 : 3)
                ? points.slice(0, -1)
                : points;
          const validPts =
            regionPts.length >= (isClosed ? 3 : 2)
              ? regionPts
              : isClosed
                ? [p0, [p1[0], p0[1]] as const, p1]
                : [p0, p1];
          regionCoords = [];
          for (const pt of validPts) regionCoords.push(pt[0], pt[1]);
          const last = validPts[validPts.length - 1] ?? p1;
          fallbackLand = !options.textBoxWcs && points.length > validPts.length
            ? points[points.length - 1]!
            : [last[0] + s * 4, last[1] + s * 2.5];
        } else if (shape === 'ellipse') {
          shapeCode = REVIEW_REGION_SHAPE_CODE.ellipse;
          const cx = 0.5 * (p0[0] + p1[0]);
          const cy = 0.5 * (p0[1] + p1[1]);
          const rx = Math.max(s * 0.5, 0.5 * Math.abs(p1[0] - p0[0]));
          const ry = Math.max(s * 0.5, 0.5 * Math.abs(p1[1] - p0[1]));
          regionCoords = [cx, cy, rx, ry];
          fallbackLand = points[2] ?? [cx + rx + s * 4, cy + ry + s * 2];
        } else if (shape === 'circle') {
          shapeCode = REVIEW_REGION_SHAPE_CODE.circle;
          const r = Math.max(s * 0.5, Math.hypot(p1[0] - p0[0], p1[1] - p0[1]));
          regionCoords = [p0[0], p0[1], r, r];
          fallbackLand = points[2] ?? [p0[0] + r + s * 4, p0[1] + r + s * 2];
        } else {
          shapeCode = shape === 'rect' ? REVIEW_REGION_SHAPE_CODE.rect : REVIEW_REGION_SHAPE_CODE['rect-cloud'];
          regionCoords = [p0[0], p0[1], p1[0], p1[1]];
          fallbackLand = points[2] ?? [Math.max(p0[0], p1[0]) + s * 4, Math.max(p0[1], p1[1]) + s * 2.5];
        }

        const tb = options.textBoxWcs ?? [
          fallbackLand[0] - s * 4,
          fallbackLand[1] - s * 1.4,
          fallbackLand[0] + s * 4,
          fallbackLand[1] + s * 1.4,
        ];
        return [
          chordLen,
          arrowSize,
          shapeCode,
          borderCode,
          tb[0],
          tb[1],
          tb[2],
          tb[3],
          ...regionCoords,
        ];
      }

      const shoulderLen = s * 3.2;
      if (points.length >= 4) {
        const land = points[points.length - 1]!;
        const flat: number[] = [chordLen, arrowSize, shoulderLen, land[0], land[1]];
        for (let i = 0; i < points.length - 1; i += 1) flat.push(points[i]![0], points[i]![1]);
        return flat;
      }
      const land: readonly [number, number] =
        points[2] ?? [Math.max(p0[0], p1[0]) + s * 4, Math.max(p0[1], p1[1]) + s * 2.5];
      return [chordLen, arrowSize, shoulderLen, p0[0], p0[1], p1[0], p1[1], land[0], land[1]];
    }
    case 'line':
      return [p0[0], p0[1], p1[0], p1[1]];
    case 'arrow':
      return [s * 1.1, p0[0], p0[1], p1[0], p1[1]];
    case 'polyline': {
      const pts = points.length >= 2 ? points : [p0, p1];
      const flat: number[] = [];
      for (const pt of pts) flat.push(pt[0], pt[1]);
      return flat;
    }
    case 'rect':
      return [p0[0], p0[1], p1[0], p1[1]];
    case 'circle': {
      const r = Math.max(s * 0.5, Math.hypot(p1[0] - p0[0], p1[1] - p0[1]));
      return [p0[0], p0[1], r];
    }
    case 'ellipse': {
      const rx = Math.max(s * 0.5, Math.abs(p1[0] - p0[0]));
      const ry = Math.max(s * 0.5, Math.abs(p1[1] - p0[1]));
      return [p0[0], p0[1], rx, ry];
    }
    case 'polygon': {
      const pts =
        points.length >= 3
          ? points
          : [p0, [p1[0], p0[1]] as const, p1];
      const flat: number[] = [];
      for (const pt of pts) flat.push(pt[0], pt[1]);
      return flat;
    }
    case 'highlighter': {
      const width = s * 1.6;
      const pts = points.length >= 2 ? points : [p0, p1];
      const flat: number[] = [width];
      for (const pt of pts) flat.push(pt[0], pt[1]);
      return flat;
    }
    case 'freehand': {
      const rdpEps = s * 0.12;
      const pts = points.length >= 2 ? points : [p0, p1];
      const flat: number[] = [rdpEps];
      for (const pt of pts) flat.push(pt[0], pt[1]);
      return flat;
    }
    case 'stamp': {
      const radius =
        points.length >= 2
          ? Math.max(s * 2.5, Math.hypot(p1[0] - p0[0], p1[1] - p0[1]))
          : s * 4.5;
      const presetCode = STAMP_PRESET_CODE[options.stampPreset ?? 'approved'];
      return [p0[0], p0[1], radius, options.stampRotationRad ?? 0, presetCode];
    }
    case 'photo-pin': {
      const pinRadius =
        points.length >= 2
          ? Math.max(s * 1.4, Math.hypot(p1[0] - p0[0], p1[1] - p0[1]))
          : s * 2.2;
      return [p0[0], p0[1], pinRadius];
    }
  }
}
