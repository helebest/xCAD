import {
  formatEvaluatedSpaceScaleBadge,
  formatMeasurementCopyText,
  type CadCamera,
  type EvaluatedMeasurement,
  type MeasureDisplayUnit,
  type MeasureSpaceDescriptor,
  type MeasureToolKind,
  type MeasurementRecord,
} from '@xcad/sdk';

export { formatEvaluatedSpaceScaleBadge, formatMeasurementCopyText };

export const MEASURE_TOOL_LABELS: Record<MeasureToolKind, string> = {
  length: '长度',
  polyline: '连续',
  area: '面积',
  angle: '角度',
  coordinate: '坐标',
  arc: '弧长',
};

export interface MeasureArcDraftGeometry {
  isCollinear: boolean;
  centerRte: [number, number];
  radiusRte: number;
  startAngleRad: number;
  sweepAngleRad: number;
  midPointRte: [number, number];
  arcLengthText: string;
  secondaryText?: string;
}

export interface TwoPointScalePopoverState {
  referenceId: number;
  anchorRte: [number, number];
  rawLength: number;
  currentDisplayLengthText: string;
  defaultUnit: MeasureDisplayUnit;
  spaceBadge: string;
}

export interface MeasureDraftOverlayState {
  tool: MeasureToolKind;
  areaMode: 'ring' | 'polygon';
  angleMode: 'two-line' | 'three-point';
  pointsRte: readonly [number, number][];
  firstLineRte: readonly [[number, number], [number, number]] | null;
  cursorRte: [number, number] | null;
  livePreviewText: string | null;
  twoPointCalActive: boolean;
  twoPointCalPointsRte: readonly [number, number][];
  arcDraft?: MeasureArcDraftGeometry | null;
}

export function formatViewportScaleRatio(viewportScale: number): string {
  if (!Number.isFinite(viewportScale) || viewportScale <= 0) {
    return '1:1';
  }
  if (Math.abs(viewportScale - 1) < 1e-6) {
    return '1:1';
  }
  if (viewportScale < 1) {
    const denom = 1 / viewportScale;
    const rounded = Math.round(denom);
    return Math.abs(denom - rounded) < 1e-3 ? `1:${rounded}` : `1:${denom.toFixed(2)}`;
  }
  const rounded = Math.round(viewportScale);
  return Math.abs(viewportScale - rounded) < 1e-3
    ? `${rounded}:1`
    : `${viewportScale.toFixed(2)}:1`;
}

export function formatMeasureSpaceBadge(space: MeasureSpaceDescriptor): string {
  if (space.kind === 'model') return '模型空间';
  if (space.kind === 'paper') return '图纸空间 1:1';
  const id = space.viewportId ?? 0;
  return `视口 #${id} (${formatViewportScaleRatio(space.viewportScale)})`;
}

export function formatEvaluatedPrimary(item: EvaluatedMeasurement): string {
  return item.primaryFormatted;
}

export function formatEvaluatedSecondary(item: EvaluatedMeasurement): string {
  return item.secondaryFormatted;
}

export function formatEvaluatedSpaceScale(item: EvaluatedMeasurement): string {
  return item.spaceScaleBadge || formatEvaluatedSpaceScaleBadge(item.record.space, item.calibrationFactor);
}

export function rteToScreen(
  camera: CadCamera,
  pt: readonly [number, number],
): [number, number] {
  return camera.worldToScreen(camera.originX + pt[0], camera.originY + pt[1]);
}

export interface MeasureSelectionCapsulePositionInput {
  camera: CadCamera;
  canvasRect: { left: number; top: number; width: number; height: number };
  item: EvaluatedMeasurement;
  viewportWidth: number;
  viewportHeight: number;
  topbarOffsetPx: number;
  measuredCardHeightPx?: number | null;
}

export interface MeasureSelectionCapsulePosition {
  leftPx: number;
  topPx: number;
  placement: 'above' | 'below';
}

export function computeMeasureSelectionCapsulePosition(
  input: MeasureSelectionCapsulePositionInput,
): MeasureSelectionCapsulePosition {
  const { camera, canvasRect, item, viewportWidth, viewportHeight, topbarOffsetPx } = input;
  const maxW = Math.max(80, camera.viewportWidth);
  const maxH = Math.max(80, camera.viewportHeight);
  const anchor = rteToScreen(camera, computeMeasurementAnchorRte(item.record));
  const [dx, dy] = item.record.calloutOffsetPx;
  const calloutCenterX = canvasRect.left + Math.min(Math.max(16, anchor[0] + dx), maxW - 16);
  const calloutCenterY = canvasRect.top + Math.min(Math.max(60, anchor[1] + dy), maxH - 60);

  const hasSecondary = Boolean(formatEvaluatedSecondary(item));
  const hasBadges =
    item.isTilted3dProjection ||
    (item.record.kind === 'area' && item.record.isSelfIntersecting);
  const estimatedCardH = hasBadges ? 68 : hasSecondary ? 48 : 30;
  const cardH =
    input.measuredCardHeightPx && input.measuredCardHeightPx > 0
      ? input.measuredCardHeightPx
      : estimatedCardH;
  const halfCardH = cardH * 0.5;

  const vw = Math.max(320, viewportWidth || canvasRect.width);
  const vh = Math.max(240, viewportHeight || canvasRect.height);
  const halfW = 104;
  const leftPx = Math.max(halfW + 12, Math.min(vw - halfW - 12, Math.round(calloutCenterX)));

  const capsuleH = 34;
  const gapPx = 8;
  const minTop = Math.round(topbarOffsetPx) + 8;
  const safeBottomMaxTop = Math.max(minTop, vh - 112);
  const viewportMaxTop = Math.max(minTop, vh - capsuleH - 8);
  const aboveTop = Math.round(calloutCenterY - halfCardH - capsuleH - gapPx);
  const belowTop = Math.round(calloutCenterY + halfCardH + gapPx);

  let placement: 'above' | 'below' = 'above';
  let topPx = aboveTop;
  if (aboveTop >= minTop) {
    const maxNonOverlappingAbove = Math.max(
      minTop,
      Math.min(safeBottomMaxTop, Math.round(calloutCenterY - halfCardH - capsuleH - 4)),
    );
    topPx = Math.min(aboveTop, maxNonOverlappingAbove);
  } else if (belowTop <= viewportMaxTop) {
    placement = 'below';
    topPx = belowTop;
  } else {
    placement = 'below';
    topPx = viewportMaxTop;
  }
  return { leftPx, topPx, placement };
}

function getArcRadiusRte(record: Extract<MeasurementRecord, { kind: 'arc' }>): number {
  const p0 = record.pointsRte[0];
  if (p0) {
    const r = Math.hypot(p0[0] - record.centerRte[0], p0[1] - record.centerRte[1]);
    if (r > 1e-9) return r;
  }
  return record.rawRadius / Math.max(1e-9, record.space.linearScale);
}

export function computeMeasurementAnchorRte(record: MeasurementRecord): [number, number] {
  switch (record.kind) {
    case 'length':
      return [(record.p0Rte[0] + record.p1Rte[0]) * 0.5, (record.p0Rte[1] + record.p1Rte[1]) * 0.5];
    case 'polyline': {
      const pts = record.pointsRte;
      if (pts.length === 0) return [0, 0];
      const midIdx = Math.floor(pts.length / 2);
      return pts[midIdx] ?? pts[pts.length - 1]!;
    }
    case 'area':
      return record.centroidRte;
    case 'angle': {
      if (record.mode === 'two-line' && record.isParallel && record.pointsRte.length >= 4) {
        const p0 = record.pointsRte[0]!;
        const p1 = record.pointsRte[1]!;
        const p2 = record.pointsRte[2]!;
        const p3 = record.pointsRte[3]!;
        return [
          0.25 * (p0[0] + p1[0] + p2[0] + p3[0]),
          0.25 * (p0[1] + p1[1] + p2[1] + p3[1]),
        ];
      }
      return record.vertexRte;
    }
    case 'coordinate':
      return record.pointRte;
    case 'arc': {
      if (Math.abs(record.sweepAngleRad) < 1e-9 && record.pointsRte.length >= 2) {
        const a = record.pointsRte[0]!;
        const b = record.pointsRte[1]!;
        return [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
      }
      const r = getArcRadiusRte(record);
      const midAng = record.startAngleRad + record.sweepAngleRad * 0.5;
      return [
        record.centerRte[0] + Math.cos(midAng) * r,
        record.centerRte[1] + Math.sin(midAng) * r,
      ];
    }
  }
}

export function computeMeasurementFocusRteBbox(
  record: MeasurementRecord,
): [number, number, number, number] {
  const expandFromPoints = (pts: ReadonlyArray<readonly [number, number]>) => {
    let minX = Number.POSITIVE_INFINITY;
    let minY = Number.POSITIVE_INFINITY;
    let maxX = Number.NEGATIVE_INFINITY;
    let maxY = Number.NEGATIVE_INFINITY;
    for (const [x, y] of pts) {
      if (x < minX) minX = x;
      if (x > maxX) maxX = x;
      if (y < minY) minY = y;
      if (y > maxY) maxY = y;
    }
    if (!Number.isFinite(minX)) return [0, 0, 1, 1] as [number, number, number, number];
    return [minX, minY, maxX, maxY] as [number, number, number, number];
  };

  switch (record.kind) {
    case 'length':
      return expandFromPoints([record.p0Rte, record.p1Rte]);
    case 'polyline':
      return expandFromPoints(record.pointsRte);
    case 'area':
      return record.bboxRte;
    case 'angle':
      return expandFromPoints([record.vertexRte, ...record.pointsRte]);
    case 'coordinate': {
      const [x, y] = record.pointRte;
      return [x - 5, y - 5, x + 5, y + 5];
    }
    case 'arc': {
      const [cx, cy] = record.centerRte;
      const r = Math.max(1e-3, getArcRadiusRte(record));
      return [cx - r, cy - r, cx + r, cy + r];
    }
  }
}

function drawTick(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  nx: number,
  ny: number,
  halfLen = 5,
): void {
  ctx.beginPath();
  ctx.moveTo(x - nx * halfLen, y - ny * halfLen);
  ctx.lineTo(x + nx * halfLen, y + ny * halfLen);
  ctx.stroke();
}

function drawPointMarker(ctx: CanvasRenderingContext2D, x: number, y: number, r = 3): void {
  ctx.beginPath();
  ctx.arc(x, y, r, 0, Math.PI * 2);
  ctx.fill();
}

function drawCrosshair(ctx: CanvasRenderingContext2D, x: number, y: number, r = 7): void {
  ctx.beginPath();
  ctx.moveTo(x - r, y);
  ctx.lineTo(x + r, y);
  ctx.moveTo(x, y - r);
  ctx.lineTo(x, y + r);
  ctx.stroke();
  ctx.beginPath();
  ctx.arc(x, y, 3.5, 0, Math.PI * 2);
  ctx.stroke();
}

function drawLeaderIfOffset(
  ctx: CanvasRenderingContext2D,
  anchorScreen: [number, number],
  offsetPx: readonly [number, number],
  color: string,
): void {
  if (Math.hypot(offsetPx[0], offsetPx[1]) < 8) return;
  ctx.save();
  ctx.setLineDash([3, 3]);
  ctx.strokeStyle = color;
  ctx.lineWidth = 1;
  ctx.globalAlpha = 0.72;
  ctx.beginPath();
  ctx.moveTo(anchorScreen[0], anchorScreen[1]);
  ctx.lineTo(anchorScreen[0] + offsetPx[0], anchorScreen[1] + offsetPx[1]);
  ctx.stroke();
  ctx.setLineDash([]);
  ctx.restore();
}

function strokeWithHalo(
  ctx: CanvasRenderingContext2D,
  tracePath: () => void,
  color: string,
  haloColor: string,
  width: number,
): void {
  ctx.strokeStyle = haloColor;
  ctx.lineWidth = width + 2;
  ctx.globalAlpha = 0.78;
  tracePath();
  ctx.stroke();

  ctx.strokeStyle = color;
  ctx.lineWidth = width;
  ctx.globalAlpha = 0.96;
  tracePath();
  ctx.stroke();
}

function drawCommittedRecord(
  ctx: CanvasRenderingContext2D,
  camera: CadCamera,
  record: MeasurementRecord,
  isSelected: boolean,
  primaryColor: string,
  areaColor: string,
  selectedColor: string,
  haloColor: string,
  viewportClipPolyRte: readonly [number, number][] | null = null,
): void {
  const strokeColor = isSelected ? selectedColor : record.kind === 'area' ? areaColor : primaryColor;
  const lineWidth = isSelected ? 2.4 : 1.75;

  const hasViewportClip = Boolean(
    record.space.kind === 'viewport' && viewportClipPolyRte && viewportClipPolyRte.length >= 3,
  );
  if (hasViewportClip && viewportClipPolyRte) {
    ctx.save();
    ctx.beginPath();
    const first = rteToScreen(camera, viewportClipPolyRte[0]!);
    ctx.moveTo(first[0], first[1]);
    for (let i = 1; i < viewportClipPolyRte.length; i += 1) {
      const pt = rteToScreen(camera, viewportClipPolyRte[i]!);
      ctx.lineTo(pt[0], pt[1]);
    }
    ctx.closePath();
    ctx.clip('evenodd');
  }

  switch (record.kind) {
    case 'length': {
      const p0 = rteToScreen(camera, record.p0Rte);
      const p1 = rteToScreen(camera, record.p1Rte);
      strokeWithHalo(
        ctx,
        () => {
          ctx.beginPath();
          ctx.moveTo(p0[0], p0[1]);
          ctx.lineTo(p1[0], p1[1]);
        },
        strokeColor,
        haloColor,
        lineWidth,
      );
      const dx = p1[0] - p0[0];
      const dy = p1[1] - p0[1];
      const len = Math.hypot(dx, dy);
      if (len > 1e-3) {
        const nx = -dy / len;
        const ny = dx / len;
        ctx.strokeStyle = strokeColor;
        ctx.lineWidth = lineWidth;
        drawTick(ctx, p0[0], p0[1], nx, ny, 5.5);
        drawTick(ctx, p1[0], p1[1], nx, ny, 5.5);
      }
      ctx.fillStyle = strokeColor;
      drawPointMarker(ctx, p0[0], p0[1], 3);
      drawPointMarker(ctx, p1[0], p1[1], 3);
      break;
    }

    case 'polyline': {
      if (record.pointsRte.length < 2) break;
      const pts = record.pointsRte.map((p) => rteToScreen(camera, p));
      strokeWithHalo(
        ctx,
        () => {
          ctx.beginPath();
          ctx.moveTo(pts[0]![0], pts[0]![1]);
          for (let i = 1; i < pts.length; i += 1) {
            ctx.lineTo(pts[i]![0], pts[i]![1]);
          }
        },
        strokeColor,
        haloColor,
        lineWidth,
      );
      ctx.fillStyle = strokeColor;
      for (const p of pts) {
        drawPointMarker(ctx, p[0], p[1], 3);
      }
      break;
    }

    case 'area': {
      const loops: ReadonlyArray<ReadonlyArray<readonly [number, number]>> =
        record.ringLoopsRte.length > 0
          ? record.ringLoopsRte
          : record.pointsRte.length >= 3
            ? [record.pointsRte]
            : [];
      if (loops.length === 0) break;

      const traceLoops = () => {
        ctx.beginPath();
        for (const loop of loops) {
          if (loop.length < 3) continue;
          const first = rteToScreen(camera, loop[0]!);
          ctx.moveTo(first[0], first[1]);
          for (let i = 1; i < loop.length; i += 1) {
            const pt = rteToScreen(camera, loop[i]!);
            ctx.lineTo(pt[0], pt[1]);
          }
          ctx.closePath();
        }
      };

      ctx.fillStyle = strokeColor;
      ctx.globalAlpha = isSelected ? 0.24 : 0.16;
      traceLoops();
      ctx.fill('evenodd');

      strokeWithHalo(ctx, traceLoops, strokeColor, haloColor, lineWidth);

      const c = rteToScreen(camera, record.centroidRte);
      ctx.strokeStyle = strokeColor;
      ctx.lineWidth = 1.4;
      ctx.globalAlpha = 0.9;
      drawCrosshair(ctx, c[0], c[1], 5);
      break;
    }

    case 'angle': {
      if (record.mode === 'two-line' && record.isParallel) {
        if (record.pointsRte.length >= 4) {
          const a0 = rteToScreen(camera, record.pointsRte[0]!);
          const a1 = rteToScreen(camera, record.pointsRte[1]!);
          const b0 = rteToScreen(camera, record.pointsRte[2]!);
          const b1 = rteToScreen(camera, record.pointsRte[3]!);
          strokeWithHalo(
            ctx,
            () => {
              ctx.beginPath();
              ctx.moveTo(a0[0], a0[1]);
              ctx.lineTo(a1[0], a1[1]);
              ctx.moveTo(b0[0], b0[1]);
              ctx.lineTo(b1[0], b1[1]);
            },
            selectedColor,
            haloColor,
            lineWidth,
          );
        }
        break;
      }

      const v = rteToScreen(camera, record.vertexRte);
      if (record.mode === 'three-point' && record.pointsRte.length >= 3) {
        const p1 = rteToScreen(camera, record.pointsRte[1]!);
        const p2 = rteToScreen(camera, record.pointsRte[2]!);
        strokeWithHalo(
          ctx,
          () => {
            ctx.beginPath();
            ctx.moveTo(v[0], v[1]);
            ctx.lineTo(p1[0], p1[1]);
            ctx.moveTo(v[0], v[1]);
            ctx.lineTo(p2[0], p2[1]);
          },
          strokeColor,
          haloColor,
          lineWidth,
        );
      } else if (record.pointsRte.length >= 4) {
        const a0 = rteToScreen(camera, record.pointsRte[0]!);
        const a1 = rteToScreen(camera, record.pointsRte[1]!);
        const b0 = rteToScreen(camera, record.pointsRte[2]!);
        const b1 = rteToScreen(camera, record.pointsRte[3]!);
        strokeWithHalo(
          ctx,
          () => {
            ctx.beginPath();
            ctx.moveTo(a0[0], a0[1]);
            ctx.lineTo(a1[0], a1[1]);
            ctx.moveTo(b0[0], b0[1]);
            ctx.lineTo(b1[0], b1[1]);
          },
          strokeColor,
          haloColor,
          lineWidth,
        );
      }

      if (!(record.angleDeg <= 1e-9 && record.isParallel)) {
        const camRot = camera.rotationRad ?? 0;
        const a1 = -((record.ray1RteAngleRad ?? record.ray1AngleRad) + camRot);
        const a2 = -((record.ray2RteAngleRad ?? record.ray2AngleRad) + camRot);
        let ccwDelta = a2 - a1;
        while (ccwDelta > Math.PI) ccwDelta -= Math.PI * 2;
        while (ccwDelta < -Math.PI) ccwDelta += Math.PI * 2;
        ctx.strokeStyle = strokeColor;
        ctx.lineWidth = 1.6;
        ctx.globalAlpha = 0.92;
        ctx.beginPath();
        ctx.arc(v[0], v[1], 28, a1, a1 + ccwDelta, ccwDelta < 0);
        ctx.stroke();
      }

      ctx.fillStyle = strokeColor;
      drawPointMarker(ctx, v[0], v[1], 3);
      break;
    }

    case 'coordinate': {
      const p = rteToScreen(camera, record.pointRte);
      ctx.strokeStyle = haloColor;
      ctx.lineWidth = 3.5;
      ctx.globalAlpha = 0.8;
      drawCrosshair(ctx, p[0], p[1], 7);
      ctx.strokeStyle = strokeColor;
      ctx.lineWidth = lineWidth;
      ctx.globalAlpha = 1;
      drawCrosshair(ctx, p[0], p[1], 7);
      break;
    }

    case 'arc': {
      const isCollinear = Math.abs(record.sweepAngleRad) < 1e-9 || record.rawRadius <= 1e-12;
      if (isCollinear && record.pointsRte.length >= 2) {
        const p0 = rteToScreen(camera, record.pointsRte[0]!);
        const p1 = rteToScreen(camera, record.pointsRte[1]!);
        strokeWithHalo(
          ctx,
          () => {
            ctx.beginPath();
            ctx.moveTo(p0[0], p0[1]);
            ctx.lineTo(p1[0], p1[1]);
          },
          strokeColor,
          haloColor,
          lineWidth + 0.25,
        );
        ctx.strokeStyle = strokeColor;
        ctx.lineWidth = 1.3;
        ctx.globalAlpha = 0.9;
        for (const pt of record.pointsRte) {
          const sp = rteToScreen(camera, pt);
          drawCrosshair(ctx, sp[0], sp[1], 5);
        }
        break;
      }

      const c = rteToScreen(camera, record.centerRte);
      const rRte = getArcRadiusRte(record);
      const radiusPx = Math.max(1, rRte * camera.scale);
      const isFull = Math.abs(record.sweepAngleRad) >= Math.PI * 2 - 1e-4;
      const startScreen = -(record.startAngleRad + (camera.rotationRad ?? 0));
      const endScreen = startScreen - record.sweepAngleRad;

      if (record.mode === 'three-point' && !isFull) {
        const steps = Math.max(
          64,
          Math.ceil((Math.abs(record.sweepAngleRad) / (Math.PI * 2)) * 96),
        );
        strokeWithHalo(
          ctx,
          () => {
            ctx.beginPath();
            for (let i = 0; i <= steps; i += 1) {
              const ang = record.startAngleRad + (record.sweepAngleRad * i) / steps;
              const pt = rteToScreen(camera, [
                record.centerRte[0] + Math.cos(ang) * rRte,
                record.centerRte[1] + Math.sin(ang) * rRte,
              ]);
              if (i === 0) ctx.moveTo(pt[0], pt[1]);
              else ctx.lineTo(pt[0], pt[1]);
            }
          },
          strokeColor,
          haloColor,
          lineWidth + 0.25,
        );
      } else {
        strokeWithHalo(
          ctx,
          () => {
            ctx.beginPath();
            if (isFull) {
              ctx.arc(c[0], c[1], radiusPx, 0, Math.PI * 2);
            } else {
              ctx.arc(c[0], c[1], radiusPx, startScreen, endScreen, record.sweepAngleRad > 0);
            }
          },
          strokeColor,
          haloColor,
          lineWidth + 0.25,
        );
      }

      // Draw dashed chord P_start -> P_end for 3-point arcs (and non-full arcs with endpoints)
      if (!isFull && record.pointsRte.length >= 2) {
        const chordA = rteToScreen(camera, record.pointsRte[0]!);
        const chordB = rteToScreen(camera, record.pointsRte[1]!);
        ctx.save();
        ctx.setLineDash([5, 4]);
        ctx.strokeStyle = strokeColor;
        ctx.lineWidth = 1.25;
        ctx.globalAlpha = 0.72;
        ctx.beginPath();
        ctx.moveTo(chordA[0], chordA[1]);
        ctx.lineTo(chordB[0], chordB[1]);
        ctx.stroke();
        ctx.setLineDash([]);
        ctx.restore();
      }

      ctx.strokeStyle = strokeColor;
      ctx.lineWidth = 1.3;
      ctx.globalAlpha = 0.9;
      if (record.mode === 'three-point' && record.pointsRte.length >= 3) {
        for (const pt of record.pointsRte) {
          const sp = rteToScreen(camera, pt);
          drawCrosshair(ctx, sp[0], sp[1], 5);
        }
      } else {
        drawCrosshair(ctx, c[0], c[1], 4.5);
      }
      break;
    }
  }

  if (hasViewportClip) {
    ctx.restore();
  }

  const anchorScreen = rteToScreen(camera, computeMeasurementAnchorRte(record));
  drawLeaderIfOffset(ctx, anchorScreen, record.calloutOffsetPx, strokeColor);
}

function drawDraftGeometry(
  ctx: CanvasRenderingContext2D,
  camera: CadCamera,
  draft: MeasureDraftOverlayState,
  draftColor: string,
  areaColor: string,
  haloColor: string,
): void {
  const pts = draft.twoPointCalActive ? draft.twoPointCalPointsRte : draft.pointsRte;
  const cursor = draft.cursorRte;

  ctx.save();
  ctx.lineJoin = 'round';
  ctx.lineCap = 'round';

  if (!draft.twoPointCalActive && draft.firstLineRte) {
    const a = rteToScreen(camera, draft.firstLineRte[0]);
    const b = rteToScreen(camera, draft.firstLineRte[1]);
    strokeWithHalo(
      ctx,
      () => {
        ctx.beginPath();
        ctx.moveTo(a[0], a[1]);
        ctx.lineTo(b[0], b[1]);
      },
      draftColor,
      haloColor,
      2.2,
    );
  }

  if (pts.length === 0) {
    ctx.restore();
    return;
  }

  const screenPts = pts.map((p) => rteToScreen(camera, p));
  const cursorScreen = cursor ? rteToScreen(camera, cursor) : null;

  // Dedicated 3-point directed arc preview (step-2 dashed chord -> step-3 >=64-segment arc + dashed chord + 3 crosshairs)
  if (!draft.twoPointCalActive && draft.tool === 'arc') {
    if (screenPts.length === 1) {
      if (cursorScreen) {
        ctx.setLineDash([6, 4]);
        ctx.strokeStyle = draftColor;
        ctx.lineWidth = 1.6;
        ctx.globalAlpha = 0.92;
        ctx.beginPath();
        ctx.moveTo(screenPts[0]![0], screenPts[0]![1]);
        ctx.lineTo(cursorScreen[0], cursorScreen[1]);
        ctx.stroke();
        ctx.setLineDash([]);
      }
      ctx.strokeStyle = draftColor;
      ctx.lineWidth = 1.4;
      ctx.globalAlpha = 1;
      drawCrosshair(ctx, screenPts[0]![0], screenPts[0]![1], 5.5);
      ctx.restore();
      return;
    }

    if (screenPts.length >= 2) {
      const sStart = screenPts[0]!;
      const sEnd = screenPts[1]!;

      // Dashed chord P_start -> P_end
      ctx.setLineDash([5, 4]);
      ctx.strokeStyle = draftColor;
      ctx.lineWidth = 1.35;
      ctx.globalAlpha = 0.78;
      ctx.beginPath();
      ctx.moveTo(sStart[0], sStart[1]);
      ctx.lineTo(sEnd[0], sEnd[1]);
      ctx.stroke();
      ctx.setLineDash([]);

      const arcDraft = draft.arcDraft;
      if (arcDraft && !arcDraft.isCollinear && Math.abs(arcDraft.sweepAngleRad) > 1e-9) {
        const steps = Math.max(64, Math.ceil((Math.abs(arcDraft.sweepAngleRad) / (Math.PI * 2)) * 96));
        strokeWithHalo(
          ctx,
          () => {
            ctx.beginPath();
            for (let i = 0; i <= steps; i += 1) {
              const ang = arcDraft.startAngleRad + (arcDraft.sweepAngleRad * i) / steps;
              const pt = rteToScreen(camera, [
                arcDraft.centerRte[0] + Math.cos(ang) * arcDraft.radiusRte,
                arcDraft.centerRte[1] + Math.sin(ang) * arcDraft.radiusRte,
              ]);
              if (i === 0) ctx.moveTo(pt[0], pt[1]);
              else ctx.lineTo(pt[0], pt[1]);
            }
          },
          draftColor,
          haloColor,
          2.0,
        );
      } else {
        // Collinear fallback: solid chord segment
        strokeWithHalo(
          ctx,
          () => {
            ctx.beginPath();
            ctx.moveTo(sStart[0], sStart[1]);
            ctx.lineTo(sEnd[0], sEnd[1]);
          },
          draftColor,
          haloColor,
          1.8,
        );
      }

      // 3 crosshairs (P_start, P_end, cursor P_on)
      ctx.strokeStyle = draftColor;
      ctx.lineWidth = 1.4;
      ctx.globalAlpha = 1;
      drawCrosshair(ctx, sStart[0], sStart[1], 5.5);
      drawCrosshair(ctx, sEnd[0], sEnd[1], 5.5);
      if (cursorScreen) {
        drawCrosshair(ctx, cursorScreen[0], cursorScreen[1], 5.5);
      }
      ctx.restore();
      return;
    }
  }

  if (
    !draft.twoPointCalActive &&
    draft.tool === 'area' &&
    draft.areaMode === 'polygon' &&
    screenPts.length >= 2 &&
    cursorScreen
  ) {
    ctx.save();
    ctx.fillStyle = areaColor;
    ctx.globalAlpha = 0.14;
    ctx.beginPath();
    ctx.moveTo(screenPts[0]![0], screenPts[0]![1]);
    for (let i = 1; i < screenPts.length; i += 1) {
      ctx.lineTo(screenPts[i]![0], screenPts[i]![1]);
    }
    ctx.lineTo(cursorScreen[0], cursorScreen[1]);
    ctx.closePath();
    ctx.fill('evenodd');
    ctx.restore();
  }

  if (screenPts.length >= 2) {
    strokeWithHalo(
      ctx,
      () => {
        ctx.beginPath();
        ctx.moveTo(screenPts[0]![0], screenPts[0]![1]);
        for (let i = 1; i < screenPts.length; i += 1) {
          ctx.lineTo(screenPts[i]![0], screenPts[i]![1]);
        }
      },
      draftColor,
      haloColor,
      1.8,
    );
  }

  if (cursorScreen) {
    const isThreePointAngleSecondRay =
      !draft.twoPointCalActive &&
      draft.tool === 'angle' &&
      draft.angleMode === 'three-point' &&
      screenPts.length === 2;
    const anchor = isThreePointAngleSecondRay
      ? screenPts[0]!
      : screenPts[screenPts.length - 1]!;
    ctx.setLineDash([6, 4]);
    ctx.strokeStyle = draftColor;
    ctx.lineWidth = 1.6;
    ctx.globalAlpha = 0.92;
    ctx.beginPath();
    ctx.moveTo(anchor[0], anchor[1]);
    ctx.lineTo(cursorScreen[0], cursorScreen[1]);

    if (
      !draft.twoPointCalActive &&
      draft.tool === 'area' &&
      draft.areaMode === 'polygon' &&
      screenPts.length >= 2
    ) {
      ctx.lineTo(screenPts[0]![0], screenPts[0]![1]);
    }
    ctx.stroke();
    ctx.setLineDash([]);
  }

  ctx.fillStyle = draftColor;
  ctx.globalAlpha = 1;
  for (const p of screenPts) {
    drawPointMarker(ctx, p[0], p[1], 3.5);
  }

  ctx.restore();
}

export interface DrawMeasurementOverlayOptions {
  /** Override backing-store DPR (pass `1` for offscreen high-DPI capture canvases). */
  dprOverride?: number;
  /** Use crisp light-paper halo (`white`) & readable callout pill contrast on white/light paper. */
  paperLight?: boolean;
  /** Force pure black ink (`black`) for measurement strokes when exporting in monochrome CAD plot style. */
  monochrome?: boolean;
  /** Draw Canvas 2D value+unit callout pills at each measurement anchor (for static capture/print export). */
  drawCalloutLabels?: boolean;
}

interface MeasureOverlayThemePalette {
  primaryColor: string;
  areaColor: string;
  selectedColor: string;
  haloColor: string;
  pillBg: string;
  pillBorder: string;
  pillText: string;
  fontSans: string;
}

const DEFAULT_OVERLAY_PALETTE: MeasureOverlayThemePalette = {
  primaryColor: 'currentColor',
  areaColor: 'currentColor',
  selectedColor: 'currentColor',
  haloColor: 'currentColor',
  pillBg: 'currentColor',
  pillBorder: 'currentColor',
  pillText: 'currentColor',
  fontSans: '',
};

let cachedOverlayThemeKey: string | null = null;
let cachedOverlayPalette: MeasureOverlayThemePalette = DEFAULT_OVERLAY_PALETTE;

function readOverlayThemePalette(): MeasureOverlayThemePalette {
  if (typeof window === 'undefined' || typeof document === 'undefined') {
    return DEFAULT_OVERLAY_PALETTE;
  }
  const root = document.documentElement;
  const themeKey = root.getAttribute('data-theme') ?? '';
  if (cachedOverlayThemeKey === themeKey) {
    return cachedOverlayPalette;
  }
  const style = window.getComputedStyle(root);
  const read = (token: string) => style.getPropertyValue(token).trim() || 'currentColor';
  cachedOverlayThemeKey = themeKey;
  cachedOverlayPalette = {
    primaryColor: read('--color-sheet-tint-1'),
    areaColor: read('--color-sheet-tint-4'),
    selectedColor: read('--color-status-warning'),
    haloColor: read('--color-background'),
    pillBg: read('--color-surface-elevated'),
    pillBorder: read('--color-border'),
    pillText: read('--color-foreground'),
    fontSans: style.getPropertyValue('--font-sans').trim(),
  };
  return cachedOverlayPalette;
}

function buildCanvasSansFont(weight: 400 | 500, sizePx: number, family: string): string {
  const clamped = Math.max(10, Math.min(36, Math.round(sizePx)));
  return family ? `${weight} ${clamped}px ${family}` : `${weight} ${clamped}px`;
}

function isPointInPolygon2D(
  pt: readonly [number, number],
  poly: readonly [number, number][],
): boolean {
  let inside = false;
  const px = pt[0];
  const py = pt[1];
  for (let i = 0, j = poly.length - 1; i < poly.length; j = i++) {
    const xi = poly[i]![0];
    const yi = poly[i]![1];
    const xj = poly[j]![0];
    const yj = poly[j]![1];
    const intersects = yi > py !== yj > py && px < ((xj - xi) * (py - yi)) / (yj - yi) + xi;
    if (intersects) inside = !inside;
  }
  return inside;
}

function drawMeasurementCalloutPill(
  ctx: CanvasRenderingContext2D,
  camera: CadCamera,
  item: EvaluatedMeasurement,
  pillBg: string,
  pillBorder: string,
  pillText: string,
  clipPoly: readonly [number, number][] | null,
  fontSansFamily: string,
  index1Based?: number,
): void {
  const anchorRte = computeMeasurementAnchorRte(item.record);
  if (clipPoly && clipPoly.length >= 3 && !isPointInPolygon2D(anchorRte, clipPoly)) {
    return;
  }
  const [ax, ay] = rteToScreen(camera, anchorRte);
  // Cull off-viewport / off-window measurement anchors so pills never pile along the export border.
  if (ax < 0 || ax > camera.viewportWidth || ay < 0 || ay > camera.viewportHeight) {
    return;
  }
  const cx = ax + item.record.calloutOffsetPx[0];
  const cy = ay + item.record.calloutOffsetPx[1] - 18;
  const rawLabel = formatEvaluatedPrimary(item);
  if (!rawLabel) return;
  const label = index1Based && index1Based > 0 ? `M${index1Based} ${rawLabel}` : rawLabel;

  ctx.save();
  ctx.font = buildCanvasSansFont(500, 13, fontSansFamily);
  const metrics = ctx.measureText(label);
  const padX = 8;
  const pillW = Math.max(40, Math.ceil(metrics.width + padX * 2));
  const pillH = 22;
  const rawLeft = cx - pillW * 0.5;
  const rawTop = cy - pillH * 0.5;
  if (
    rawLeft + pillW < 0 ||
    rawLeft > camera.viewportWidth ||
    rawTop + pillH < 0 ||
    rawTop > camera.viewportHeight
  ) {
    ctx.restore();
    return;
  }
  const left = Math.max(4, Math.min(camera.viewportWidth - pillW - 4, rawLeft));
  const top = Math.max(4, Math.min(camera.viewportHeight - pillH - 4, rawTop));

  ctx.globalAlpha = 0.96;
  ctx.fillStyle = pillBg;
  ctx.strokeStyle = pillBorder;
  ctx.lineWidth = 1.25;
  ctx.beginPath();
  if (typeof ctx.roundRect === 'function') {
    ctx.roundRect(left, top, pillW, pillH, 4);
  } else {
    ctx.rect(left, top, pillW, pillH);
  }
  ctx.fill();
  ctx.stroke();

  ctx.fillStyle = pillText;
  ctx.textAlign = 'center';
  ctx.textBaseline = 'middle';
  ctx.fillText(label, left + pillW * 0.5, top + pillH * 0.5 + 0.5);
  ctx.restore();
}

/**
 * Draws all committed session measurements and live rubber-band draft geometry
 * onto a DPR-scaled 2D overlay canvas strictly using semantic CSS tokens.
 */
export function drawMeasurementOverlay(
  canvas: HTMLCanvasElement,
  camera: CadCamera,
  items: readonly EvaluatedMeasurement[],
  selectedId: string | null,
  draft: MeasureDraftOverlayState | null,
  getViewportClipPolygon?: (viewportId: number) => readonly [number, number][] | null,
  options?: DrawMeasurementOverlayOptions,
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

  const hasDraft = Boolean(
    draft &&
      (draft.pointsRte.length > 0 ||
        draft.firstLineRte !== null ||
        draft.twoPointCalPointsRte.length > 0),
  );
  if (items.length === 0 && !hasDraft) {
    ctx.restore();
    return 0;
  }

  const palette = readOverlayThemePalette();
  const paperLight = Boolean(options?.paperLight);
  const monochrome = Boolean(options?.monochrome);
  const primaryColor = monochrome ? 'black' : palette.primaryColor;
  const areaColor = monochrome ? 'black' : palette.areaColor;
  const selectedColor = palette.selectedColor;
  const haloColor = paperLight ? 'white' : palette.haloColor;
  const pillBg = paperLight ? 'white' : palette.pillBg;
  const pillBorder = monochrome
    ? 'black'
    : paperLight
      ? palette.primaryColor
      : palette.pillBorder;
  const pillText = paperLight ? 'black' : palette.pillText;

  ctx.scale(dpr, dpr);
  ctx.lineJoin = 'round';
  ctx.lineCap = 'round';

  const clipCache = new Map<number, readonly [number, number][] | null>();
  for (let idx = 0; idx < items.length; idx += 1) {
    const item = items[idx]!;
    let clipPoly: readonly [number, number][] | null = null;
    if (
      item.record.space.kind === 'viewport' &&
      item.record.space.viewportId !== null &&
      getViewportClipPolygon
    ) {
      const vpId = item.record.space.viewportId;
      if (clipCache.has(vpId)) {
        clipPoly = clipCache.get(vpId) ?? null;
      } else {
        clipPoly = getViewportClipPolygon(vpId) ?? null;
        clipCache.set(vpId, clipPoly);
      }
    }
    drawCommittedRecord(
      ctx,
      camera,
      item.record,
      item.record.id === selectedId,
      primaryColor,
      areaColor,
      selectedColor,
      haloColor,
      clipPoly,
    );
    if (options?.drawCalloutLabels) {
      drawMeasurementCalloutPill(
        ctx,
        camera,
        item,
        pillBg,
        pillBorder,
        pillText,
        clipPoly,
        palette.fontSans,
        idx + 1,
      );
    }
  }

  if (draft && hasDraft) {
    drawDraftGeometry(ctx, camera, draft, selectedColor, areaColor, haloColor);
  }

  ctx.restore();
  return items.length;
}
