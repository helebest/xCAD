import {
  STAMP_PRESET_CODE,
  type MarkupKind,
  type StampPresetId,
} from './types.js';

export interface BuildMarkupParamsOptions {
  /** Approximate world units per ~12px UI scale (used to lock chord length, arrow size, stamp radius). */
  worldUnitScale: number;
  bordered?: boolean;
  stampPreset?: StampPresetId;
  stampRotationRad?: number;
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
      offset = params.length >= 11 ? 5 : 3;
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
      const chordLen = s * 1.4;
      return [chordLen, p0[0], p0[1], p1[0], p1[1]];
    }
    case 'rev-cloud-poly': {
      const chordLen = s * 1.4;
      const pts =
        points.length >= 3
          ? points
          : [p0, [p1[0], p0[1]] as const, p1];
      const flat: number[] = [chordLen];
      for (const pt of pts) flat.push(pt[0], pt[1]);
      return flat;
    }
    case 'rev-cloud-leader': {
      const chordLen = s * 1.4;
      const arrowSize = s * 1.1;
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
