import type { WorldCoords } from './types.js';

const MIN_SCALE = 1e-7;
const MAX_SCALE = 1e7;

/**
 * Double-precision (`Float64`) 2D CAD camera.
 * Keeps world-space camera center and extents in IEEE 754 `Float64` (`number`) on CPU,
 * subtracting the RTE `origin_f64` in `Float64` before producing the `Float32` clip matrix
 * for GPU upload so geodetic (`10^8`) coordinates retain full sub-millimeter precision.
 */
export class CadCamera {
  centerX = 0;
  centerY = 0;
  /** CSS pixels per world unit (`Float64`). */
  scale = 1;
  /** Baseline CSS pixels per world unit after `fitExtents()`, used for 100% zoom display. */
  fitScale = 1;
  viewportWidth = 1;
  viewportHeight = 1;
  dpr = 1;
  originX = 0;
  originY = 0;
  /** View rotation angle in radians (CCW in CAD world coordinates, default `0`). */
  rotationRad = 0;

  setRotationRad(rad: number): void {
    this.rotationRad = Number.isFinite(rad) ? rad : 0;
  }

  setViewport(cssWidth: number, cssHeight: number, dpr: number): void {
    this.viewportWidth = Math.max(1, cssWidth);
    this.viewportHeight = Math.max(1, cssHeight);
    this.dpr = Math.max(1, dpr);
  }

  setOrigin(origin: readonly [number, number]): void {
    this.originX = Number.isFinite(origin[0]) ? origin[0] : 0;
    this.originY = Number.isFinite(origin[1]) ? origin[1] : 0;
  }

  /** Fits the camera to WCS extents `[minX, minY, maxX, maxY]` with optional margin ratio. */
  fitExtents(extents: readonly [number, number, number, number], paddingRatio = 0.08): void {
    const [minX, minY, maxX, maxY] = extents;
    const finite =
      Number.isFinite(minX) &&
      Number.isFinite(minY) &&
      Number.isFinite(maxX) &&
      Number.isFinite(maxY);

    if (!finite) {
      this.centerX = this.originX;
      this.centerY = this.originY;
      this.scale = 1;
      this.fitScale = 1;
      return;
    }

    const spanX = Math.max(1e-6, maxX - minX);
    const spanY = Math.max(1e-6, maxY - minY);
    const cosAbs = Math.abs(Math.cos(this.rotationRad));
    const sinAbs = Math.abs(Math.sin(this.rotationRad));
    const rotSpanX = Math.max(1e-6, spanX * cosAbs + spanY * sinAbs);
    const rotSpanY = Math.max(1e-6, spanX * sinAbs + spanY * cosAbs);
    this.centerX = (minX + maxX) * 0.5;
    this.centerY = (minY + maxY) * 0.5;

    const usableW = Math.max(1, this.viewportWidth * (1 - paddingRatio * 2));
    const usableH = Math.max(1, this.viewportHeight * (1 - paddingRatio * 2));
    const nextScale = Math.min(usableW / rotSpanX, usableH / rotSpanY);
    this.scale = clampScale(Number.isFinite(nextScale) && nextScale > 0 ? nextScale : 1);
    this.fitScale = this.scale;
  }

  /** Pans the camera by a screen delta in CSS pixels (dragging right moves drawing right). */
  panByScreenDelta(dxCss: number, dyCss: number): void {
    if (!Number.isFinite(dxCss) || !Number.isFinite(dyCss)) return;
    const vx = -dxCss / this.scale;
    const vy = dyCss / this.scale;
    if (Math.abs(this.rotationRad) < 1e-12) {
      this.centerX += vx;
      this.centerY += vy;
      return;
    }
    const c = Math.cos(this.rotationRad);
    const s = Math.sin(this.rotationRad);
    this.centerX += vx * c + vy * s;
    this.centerY += -vx * s + vy * c;
  }

  /** Zooms by `factor` (> 1 zooms in) anchored at the given CSS cursor position. */
  zoomAtScreenPoint(factor: number, screenXCss: number, screenYCss: number): void {
    if (!Number.isFinite(factor) || factor <= 0) return;
    const before = this.screenToWorld(screenXCss, screenYCss);
    this.scale = clampScale(this.scale * factor);
    const after = this.screenToWorld(screenXCss, screenYCss);
    this.centerX += before.x - after.x;
    this.centerY += before.y - after.y;
  }

  /** Fits the camera to a screen-space window rectangle defined in CSS pixels. */
  zoomToScreenWindow(x0Css: number, y0Css: number, x1Css: number, y1Css: number): void {
    const minSx = Math.min(x0Css, x1Css);
    const maxSx = Math.max(x0Css, x1Css);
    const minSy = Math.min(y0Css, y1Css);
    const maxSy = Math.max(y0Css, y1Css);
    const winW = maxSx - minSx;
    const winH = maxSy - minSy;
    if (winW < 4 || winH < 4) return;

    const center = this.screenToWorld((minSx + maxSx) * 0.5, (minSy + maxSy) * 0.5);
    this.centerX = center.x;
    this.centerY = center.y;
    this.scale = clampScale(
      this.scale * Math.min(this.viewportWidth / winW, this.viewportHeight / winH) * 0.96,
    );
  }

  /**
   * Returns the world-space axis-aligned bounding box `[minX, minY, maxX, maxY]` tightly
   * enclosing all 4 viewport corners (exact under arbitrary `rotationRad`).
   */
  getVisibleWorldBbox(): [number, number, number, number] {
    const w = this.viewportWidth;
    const h = this.viewportHeight;
    const c0 = this.screenToWorld(0, 0);
    const c1 = this.screenToWorld(w, 0);
    const c2 = this.screenToWorld(w, h);
    const c3 = this.screenToWorld(0, h);
    return [
      Math.min(c0.x, c1.x, c2.x, c3.x),
      Math.min(c0.y, c1.y, c2.y, c3.y),
      Math.max(c0.x, c1.x, c2.x, c3.x),
      Math.max(c0.y, c1.y, c2.y, c3.y),
    ];
  }

  /** Converts CSS screen coordinates (origin top-left) to `Float64` WCS coordinates. */
  screenToWorld(screenXCss: number, screenYCss: number): WorldCoords {
    const vx = (screenXCss - this.viewportWidth * 0.5) / this.scale;
    const vy = (this.viewportHeight * 0.5 - screenYCss) / this.scale;
    if (Math.abs(this.rotationRad) < 1e-12) {
      return {
        x: this.centerX + vx,
        y: this.centerY + vy,
      };
    }
    const c = Math.cos(this.rotationRad);
    const s = Math.sin(this.rotationRad);
    return {
      x: this.centerX + vx * c + vy * s,
      y: this.centerY - vx * s + vy * c,
    };
  }

  /** Converts `Float64` WCS coordinates to CSS screen coordinates (origin top-left). */
  worldToScreen(wx: number, wy: number): [number, number] {
    const dx = wx - this.centerX;
    const dy = wy - this.centerY;
    if (Math.abs(this.rotationRad) < 1e-12) {
      const sx = dx * this.scale + this.viewportWidth * 0.5;
      const sy = this.viewportHeight * 0.5 - dy * this.scale;
      return [sx, sy];
    }
    const c = Math.cos(this.rotationRad);
    const s = Math.sin(this.rotationRad);
    const vx = dx * c - dy * s;
    const vy = dx * s + dy * c;
    return [
      vx * this.scale + this.viewportWidth * 0.5,
      this.viewportHeight * 0.5 - vy * this.scale,
    ];
  }

  /**
   * Projects an RTE 2D coordinate `[rx, ry]` into physical WebGL framebuffer pixel
   * coordinates (origin bottom-left) for `gl.scissor`.
   */
  rteToFramebufferPx(rx: number, ry: number): [number, number] {
    const dx = rx + this.originX - this.centerX;
    const dy = ry + this.originY - this.centerY;
    if (Math.abs(this.rotationRad) < 1e-12) {
      const fx = (dx * this.scale + this.viewportWidth * 0.5) * this.dpr;
      const fy = (dy * this.scale + this.viewportHeight * 0.5) * this.dpr;
      return [fx, fy];
    }
    const c = Math.cos(this.rotationRad);
    const s = Math.sin(this.rotationRad);
    const vx = dx * c - dy * s;
    const vy = dx * s + dy * c;
    return [
      (vx * this.scale + this.viewportWidth * 0.5) * this.dpr,
      (vy * this.scale + this.viewportHeight * 0.5) * this.dpr,
    ];
  }

  /**
   * Computes the column-major 3×3 `Float32` RTE-to-NDC transform matrix.
   * Subtraction `(center - origin)` occurs strictly in `Float64` before casting to `Float32`.
   */
  getRteToClipMatrix3(out?: Float32Array): Float32Array {
    const m = out ?? new Float32Array(9);
    const sx = (2 * this.scale) / this.viewportWidth;
    const sy = (2 * this.scale) / this.viewportHeight;
    const relCx = this.centerX - this.originX;
    const relCy = this.centerY - this.originY;

    if (Math.abs(this.rotationRad) < 1e-12) {
      const tx = -relCx * sx;
      const ty = -relCy * sy;
      // Column-major 3x3:
      // [ sx,  0, tx ]
      // [  0, sy, ty ]
      // [  0,  0,  1 ]
      m[0] = sx;
      m[1] = 0;
      m[2] = 0;
      m[3] = 0;
      m[4] = sy;
      m[5] = 0;
      m[6] = tx;
      m[7] = ty;
      m[8] = 1;
      return m;
    }

    const c = Math.cos(this.rotationRad);
    const s = Math.sin(this.rotationRad);
    const rotCx = relCx * c - relCy * s;
    const rotCy = relCx * s + relCy * c;
    // Column-major 3x3:
    // [  sx*c, -sx*s, -sx*rotCx ]
    // [  sy*s,  sy*c, -sy*rotCy ]
    // [     0,     0,         1 ]
    m[0] = sx * c;
    m[1] = sy * s;
    m[2] = 0;
    m[3] = -sx * s;
    m[4] = sy * c;
    m[5] = 0;
    m[6] = -sx * rotCx;
    m[7] = -sy * rotCy;
    m[8] = 1;
    return m;
  }

  /** Current zoom percentage relative to the last `fitExtents()` baseline (`100` = fitted). */
  getZoomPercent(): number {
    if (this.fitScale <= 0) return 100;
    return (this.scale / this.fitScale) * 100;
  }
}

function clampScale(s: number): number {
  return Math.min(MAX_SCALE, Math.max(MIN_SCALE, s));
}
