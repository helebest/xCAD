export const UCS_ICON_MIN_VIEWPORT_PX = 110;
export const UCS_ICON_BASE_MARGIN_LEFT_PX = 38;
export const UCS_ICON_BASE_MARGIN_BOTTOM_PX = 46;
export const UCS_ICON_SAFE_PADDING_PX = 14;
export const UCS_ICON_MODEL_ARM_PX = 44;
export const UCS_ICON_MODEL_ARROW_LEN_PX = 6;
export const UCS_ICON_MODEL_ARROW_HALF_W_PX = 3;
export const UCS_ICON_MODEL_ORIGIN_BOX_PX = 7;
export const UCS_ICON_MODEL_LABEL_DIST_PX = 54;
export const UCS_ICON_PAPER_SQUARE_PX = 6;

export type Point2D = [number, number];

export interface UcsIconGeometryOptions {
  /** True for Paper Space (draws 30°-60°-90° double set-square), false for Model Space (`X/Y` axes). */
  isPaper: boolean;
  /** View rotation angle in radians (CCW in CAD world coordinates, default `0`). */
  rotationRad?: number;
  /** Target overlay/viewport CSS width in pixels (`>= 110`). */
  widthPx: number;
  /** Target overlay/viewport CSS height in pixels (`>= 110`). */
  heightPx: number;
}

export interface UcsModelAxisGeometry {
  start: Point2D;
  tip: Point2D;
  arrowLeft: Point2D;
  arrowRight: Point2D;
  labelPos: Point2D;
  label: 'X' | 'Y';
}

export interface UcsModelIconGeometry {
  kind: 'model';
  origin: Point2D;
  rotationRad: number;
  originSquare: readonly [Point2D, Point2D, Point2D, Point2D];
  xAxis: UcsModelAxisGeometry;
  yAxis: UcsModelAxisGeometry;
}

export interface UcsPaperIconGeometry {
  kind: 'paper';
  origin: Point2D;
  rotationRad: number;
  outerTriangle: readonly [Point2D, Point2D, Point2D];
  innerTriangle: readonly [Point2D, Point2D, Point2D];
  cornerSquare: readonly [Point2D, Point2D, Point2D, Point2D];
}

export type UcsIconGeometry = UcsModelIconGeometry | UcsPaperIconGeometry;

/**
 * Rotates a local CAD world-up vector `(vx, vy)` (`+x` right, `+y` up) CCW by `rotationRad`
 * and returns a CSS screen-space offset `(dx, dy)` (`+x` right, `+y` down).
 */
function rotateWorldToScreenOffset(
  vx: number,
  vy: number,
  cosR: number,
  sinR: number,
): Point2D {
  const rx = vx * cosR - vy * sinR;
  const ry = vx * sinR + vy * cosR;
  return [rx, -ry];
}

function clampOriginInward(
  baseX: number,
  baseY: number,
  offsets: readonly Point2D[],
  widthPx: number,
  heightPx: number,
): Point2D {
  let minDx = 0;
  let maxDx = 0;
  let minDy = 0;
  let maxDy = 0;
  for (const [dx, dy] of offsets) {
    if (dx < minDx) minDx = dx;
    if (dx > maxDx) maxDx = dx;
    if (dy < minDy) minDy = dy;
    if (dy > maxDy) maxDy = dy;
  }

  const pad = UCS_ICON_SAFE_PADDING_PX;
  const minOx = pad - minDx;
  const maxOx = widthPx - pad - maxDx;
  const minOy = pad - minDy;
  const maxOy = heightPx - pad - maxDy;

  const ox =
    minOx <= maxOx ? Math.min(maxOx, Math.max(minOx, baseX)) : widthPx * 0.5 - (minDx + maxDx) * 0.5;
  const oy =
    minOy <= maxOy
      ? Math.min(maxOy, Math.max(minOy, baseY))
      : heightPx * 0.5 - (minDy + maxDy) * 0.5;
  return [ox, oy];
}

function addOrigin(origin: Point2D, offset: Point2D): Point2D {
  return [origin[0] + offset[0], origin[1] + offset[1]];
}

/**
 * Computes deterministic 2D `$UCSICON` HUD geometry in CSS screen coordinates:
 * - Returns `null` when `widthPx < 110` or `heightPx < 110`.
 * - Anchors at `(38, heightPx - 46)` and dynamically pushes inward when rotated so axes,
 *   set-square vertices, and upright `'X'`/`'Y'` labels never clip outside viewport padding.
 */
export function computeUcsIconGeometry(options: UcsIconGeometryOptions): UcsIconGeometry | null {
  const { isPaper, widthPx, heightPx } = options;
  if (
    !Number.isFinite(widthPx) ||
    !Number.isFinite(heightPx) ||
    widthPx < UCS_ICON_MIN_VIEWPORT_PX ||
    heightPx < UCS_ICON_MIN_VIEWPORT_PX
  ) {
    return null;
  }

  const rawRot = options.rotationRad ?? 0;
  const rotationRad = Number.isFinite(rawRot) ? rawRot : 0;
  const cosR = Math.cos(rotationRad);
  const sinR = Math.sin(rotationRad);
  const baseX = UCS_ICON_BASE_MARGIN_LEFT_PX;
  const baseY = heightPx - UCS_ICON_BASE_MARGIN_BOTTOM_PX;

  if (isPaper) {
    // 30°-60°-90° Paper Space double set-square (in world +Y up -> screen -Y up at 0 rad).
    const outerLocal: readonly [Point2D, Point2D, Point2D] = [
      [0, 0],
      [30, 0],
      [0, 52],
    ];
    const innerLocal: readonly [Point2D, Point2D, Point2D] = [
      [6, 8],
      [19, 8],
      [6, 30.5],
    ];
    const sq = UCS_ICON_PAPER_SQUARE_PX;
    const cornerLocal: readonly [Point2D, Point2D, Point2D, Point2D] = [
      [0, 0],
      [sq, 0],
      [sq, sq],
      [0, sq],
    ];

    const outerOff = outerLocal.map(([vx, vy]) =>
      rotateWorldToScreenOffset(vx, vy, cosR, sinR),
    ) as [Point2D, Point2D, Point2D];
    const innerOff = innerLocal.map(([vx, vy]) =>
      rotateWorldToScreenOffset(vx, vy, cosR, sinR),
    ) as [Point2D, Point2D, Point2D];
    const cornerOff = cornerLocal.map(([vx, vy]) =>
      rotateWorldToScreenOffset(vx, vy, cosR, sinR),
    ) as [Point2D, Point2D, Point2D, Point2D];

    const origin = clampOriginInward(
      baseX,
      baseY,
      [...outerOff, ...innerOff, ...cornerOff],
      widthPx,
      heightPx,
    );

    return {
      kind: 'paper',
      origin,
      rotationRad,
      outerTriangle: [
        addOrigin(origin, outerOff[0]),
        addOrigin(origin, outerOff[1]),
        addOrigin(origin, outerOff[2]),
      ],
      innerTriangle: [
        addOrigin(origin, innerOff[0]),
        addOrigin(origin, innerOff[1]),
        addOrigin(origin, innerOff[2]),
      ],
      cornerSquare: [
        addOrigin(origin, cornerOff[0]),
        addOrigin(origin, cornerOff[1]),
        addOrigin(origin, cornerOff[2]),
        addOrigin(origin, cornerOff[3]),
      ],
    };
  }

  // Model Space: 7x7 origin square + 44px +X/+Y arms + 6x3 arrowheads + 54px upright labels.
  const halfBox = UCS_ICON_MODEL_ORIGIN_BOX_PX * 0.5;
  const arm = UCS_ICON_MODEL_ARM_PX;
  const arrowBack = arm - UCS_ICON_MODEL_ARROW_LEN_PX;
  const arrowHalfW = UCS_ICON_MODEL_ARROW_HALF_W_PX;
  const labelDist = UCS_ICON_MODEL_LABEL_DIST_PX;

  const boxOff: [Point2D, Point2D, Point2D, Point2D] = [
    rotateWorldToScreenOffset(-halfBox, -halfBox, cosR, sinR),
    rotateWorldToScreenOffset(halfBox, -halfBox, cosR, sinR),
    rotateWorldToScreenOffset(halfBox, halfBox, cosR, sinR),
    rotateWorldToScreenOffset(-halfBox, halfBox, cosR, sinR),
  ];

  const xStartOff = rotateWorldToScreenOffset(halfBox, 0, cosR, sinR);
  const xTipOff = rotateWorldToScreenOffset(arm, 0, cosR, sinR);
  const xArrowLOff = rotateWorldToScreenOffset(arrowBack, arrowHalfW, cosR, sinR);
  const xArrowROff = rotateWorldToScreenOffset(arrowBack, -arrowHalfW, cosR, sinR);
  const xLabelOff = rotateWorldToScreenOffset(labelDist, 0, cosR, sinR);

  const yStartOff = rotateWorldToScreenOffset(0, halfBox, cosR, sinR);
  const yTipOff = rotateWorldToScreenOffset(0, arm, cosR, sinR);
  const yArrowLOff = rotateWorldToScreenOffset(-arrowHalfW, arrowBack, cosR, sinR);
  const yArrowROff = rotateWorldToScreenOffset(arrowHalfW, arrowBack, cosR, sinR);
  const yLabelOff = rotateWorldToScreenOffset(0, labelDist, cosR, sinR);

  const origin = clampOriginInward(
    baseX,
    baseY,
    [
      ...boxOff,
      xTipOff,
      xArrowLOff,
      xArrowROff,
      xLabelOff,
      yTipOff,
      yArrowLOff,
      yArrowROff,
      yLabelOff,
    ],
    widthPx,
    heightPx,
  );

  return {
    kind: 'model',
    origin,
    rotationRad,
    originSquare: [
      addOrigin(origin, boxOff[0]),
      addOrigin(origin, boxOff[1]),
      addOrigin(origin, boxOff[2]),
      addOrigin(origin, boxOff[3]),
    ],
    xAxis: {
      start: addOrigin(origin, xStartOff),
      tip: addOrigin(origin, xTipOff),
      arrowLeft: addOrigin(origin, xArrowLOff),
      arrowRight: addOrigin(origin, xArrowROff),
      labelPos: addOrigin(origin, xLabelOff),
      label: 'X',
    },
    yAxis: {
      start: addOrigin(origin, yStartOff),
      tip: addOrigin(origin, yTipOff),
      arrowLeft: addOrigin(origin, yArrowLOff),
      arrowRight: addOrigin(origin, yArrowROff),
      labelPos: addOrigin(origin, yLabelOff),
      label: 'Y',
    },
  };
}
