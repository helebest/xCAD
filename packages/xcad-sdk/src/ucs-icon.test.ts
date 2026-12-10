import { describe, expect, it } from 'vitest';
import { cropCanvasesForBboxToPng } from './collab/snapshot-crop.js';
import {
  CadCamera,
  TileStreamer,
  UCS_ICON_MIN_VIEWPORT_PX,
  UCS_ICON_SAFE_PADDING_PX,
  computeAlignedRteToClipMatrix3,
  computeUcsIconGeometry,
  createIdentityAlignment,
  mapCameraViewportToSheetRteRect,
} from './index.js';

describe('computeUcsIconGeometry & CadCamera 2D view rotation', () => {
  it('returns null when viewport dimensions are smaller than 110x110 px', () => {
    expect(UCS_ICON_MIN_VIEWPORT_PX).toBe(110);
    expect(computeUcsIconGeometry({ isPaper: false, widthPx: 109, heightPx: 200 })).toBeNull();
    expect(computeUcsIconGeometry({ isPaper: true, widthPx: 200, heightPx: 109 })).toBeNull();
    expect(computeUcsIconGeometry({ isPaper: false, widthPx: Number.NaN, heightPx: 200 })).toBeNull();
  });

  it('computes exact Model Space 7x7 square, 44px X/Y arms, 6x3 arrowheads, and 54px labels at 0 rad', () => {
    const geom = computeUcsIconGeometry({
      isPaper: false,
      rotationRad: 0,
      widthPx: 800,
      heightPx: 600,
    });
    expect(geom).not.toBeNull();
    expect(geom!.kind).toBe('model');
    if (geom!.kind !== 'model') return;

    expect(geom!.origin).toEqual([38, 600 - 46]);
    const [ox, oy] = geom!.origin;
    // +X arm points right 44px; label 'X' sits at +54px
    expect(geom!.xAxis.tip[0] - ox).toBeCloseTo(44, 6);
    expect(geom!.xAxis.tip[1] - oy).toBeCloseTo(0, 6);
    expect(geom!.xAxis.label).toBe('X');
    expect(geom!.xAxis.labelPos[0] - ox).toBeCloseTo(54, 6);
    expect(geom!.xAxis.labelPos[1] - oy).toBeCloseTo(0, 6);
    // Arrowhead 6x3
    expect(geom!.xAxis.arrowLeft[0] - ox).toBeCloseTo(38, 6);
    expect(Math.abs(geom!.xAxis.arrowLeft[1] - oy)).toBeCloseTo(3, 6);
    expect(Math.abs(geom!.xAxis.arrowRight[1] - oy)).toBeCloseTo(3, 6);

    // +Y arm points up (-44px in CSS screen Y); label 'Y' sits at -54px
    expect(geom!.yAxis.tip[0] - ox).toBeCloseTo(0, 6);
    expect(geom!.yAxis.tip[1] - oy).toBeCloseTo(-44, 6);
    expect(geom!.yAxis.label).toBe('Y');
    expect(geom!.yAxis.labelPos[0] - ox).toBeCloseTo(0, 6);
    expect(geom!.yAxis.labelPos[1] - oy).toBeCloseTo(-54, 6);

    // 7x7 origin square centered at origin
    const sqXs = geom!.originSquare.map((p) => p[0]);
    const sqYs = geom!.originSquare.map((p) => p[1]);
    expect(Math.max(...sqXs) - Math.min(...sqXs)).toBeCloseTo(7, 6);
    expect(Math.max(...sqYs) - Math.min(...sqYs)).toBeCloseTo(7, 6);
  });

  it('rotates Model Space axes orthogonally and clamps origin inward across all quadrants on compact 128x128 canvas', () => {
    const pad = UCS_ICON_SAFE_PADDING_PX;
    for (const deg of [0, 35, 90, 135, 180, 225, 270, 315]) {
      const rad = (deg * Math.PI) / 180;
      const geom = computeUcsIconGeometry({
        isPaper: false,
        rotationRad: rad,
        widthPx: 128,
        heightPx: 128,
      });
      expect(geom).not.toBeNull();
      if (!geom || geom.kind !== 'model') continue;

      const [ox, oy] = geom.origin;
      const vx = [geom.xAxis.tip[0] - ox, geom.xAxis.tip[1] - oy] as const;
      const vy = [geom.yAxis.tip[0] - ox, geom.yAxis.tip[1] - oy] as const;
      expect(Math.hypot(vx[0], vx[1])).toBeCloseTo(44, 5);
      expect(Math.hypot(vy[0], vy[1])).toBeCloseTo(44, 5);
      // Strictly orthogonal
      expect(vx[0] * vy[0] + vx[1] * vy[1]).toBeCloseTo(0, 5);

      // All endpoints, square corners, and label centers must remain inside safe padding!
      const pts: Array<readonly [number, number]> = [
        geom.origin,
        geom.xAxis.tip,
        geom.xAxis.labelPos,
        geom.yAxis.tip,
        geom.yAxis.labelPos,
        ...geom.originSquare,
      ];
      for (const [px, py] of pts) {
        expect(px).toBeGreaterThanOrEqual(pad - 1e-4);
        expect(px).toBeLessThanOrEqual(128 - pad + 1e-4);
        expect(py).toBeGreaterThanOrEqual(pad - 1e-4);
        expect(py).toBeLessThanOrEqual(128 - pad + 1e-4);
      }
    }
  });

  it('computes Paper Space 30-60-90 double set-square triangle and 6x6 corner square with rotation clamping', () => {
    const geom0 = computeUcsIconGeometry({
      isPaper: true,
      rotationRad: 0,
      widthPx: 800,
      heightPx: 600,
    });
    expect(geom0).not.toBeNull();
    expect(geom0!.kind).toBe('paper');
    if (geom0!.kind !== 'paper') return;

    const [ox, oy] = geom0!.origin;
    expect(geom0!.outerTriangle[0]).toEqual([ox, oy]);
    expect(geom0!.outerTriangle[1][0] - ox).toBeCloseTo(30, 6);
    expect(geom0!.outerTriangle[1][1] - oy).toBeCloseTo(0, 6);
    expect(geom0!.outerTriangle[2][0] - ox).toBeCloseTo(0, 6);
    expect(geom0!.outerTriangle[2][1] - oy).toBeCloseTo(-52, 6);

    expect(geom0!.innerTriangle[0][0] - ox).toBeCloseTo(6, 6);
    expect(geom0!.innerTriangle[0][1] - oy).toBeCloseTo(-8, 6);
    expect(geom0!.innerTriangle[1][0] - ox).toBeCloseTo(19, 6);
    expect(geom0!.innerTriangle[1][1] - oy).toBeCloseTo(-8, 6);
    expect(geom0!.innerTriangle[2][0] - ox).toBeCloseTo(6, 6);
    expect(geom0!.innerTriangle[2][1] - oy).toBeCloseTo(-30.5, 6);

    const sqXs = geom0!.cornerSquare.map((p) => p[0]);
    const sqYs = geom0!.cornerSquare.map((p) => p[1]);
    expect(Math.max(...sqXs) - Math.min(...sqXs)).toBeCloseTo(6, 6);
    expect(Math.max(...sqYs) - Math.min(...sqYs)).toBeCloseTo(6, 6);

    // Rotated 180 deg on compact 128x128 canvas stays inside safe padding.
    const geom180 = computeUcsIconGeometry({
      isPaper: true,
      rotationRad: Math.PI,
      widthPx: 128,
      heightPx: 128,
    });
    expect(geom180?.kind).toBe('paper');
    if (geom180?.kind === 'paper') {
      for (const [px, py] of [
        ...geom180.outerTriangle,
        ...geom180.innerTriangle,
        ...geom180.cornerSquare,
      ]) {
        expect(px).toBeGreaterThanOrEqual(UCS_ICON_SAFE_PADDING_PX - 1e-4);
        expect(px).toBeLessThanOrEqual(128 - UCS_ICON_SAFE_PADDING_PX + 1e-4);
        expect(py).toBeGreaterThanOrEqual(UCS_ICON_SAFE_PADDING_PX - 1e-4);
        expect(py).toBeLessThanOrEqual(128 - UCS_ICON_SAFE_PADDING_PX + 1e-4);
      }
    }
  });

  it('supports CadCamera 2D rotationRad with exact screenToWorld/worldToScreen roundtrip and clip matrix', () => {
    const cam = new CadCamera();
    cam.setViewport(800, 600, 1);
    cam.setOrigin([1000, 2000]);
    cam.centerX = 1000;
    cam.centerY = 2000;
    cam.scale = 2;
    cam.setRotationRad(Math.PI / 2);

    // World point +10 along +X from center rotates CCW 90 deg -> UP (-20 px in screen Y).
    const [sx, sy] = cam.worldToScreen(1010, 2000);
    expect(sx).toBeCloseTo(400, 6);
    expect(sy).toBeCloseTo(280, 6);

    const rt = cam.screenToWorld(sx, sy);
    expect(rt.x).toBeCloseTo(1010, 6);
    expect(rt.y).toBeCloseTo(2000, 6);

    // RTE-to-Clip matrix maps RTE (+10, 0) to NDC (0, +20 / 300).
    const m = cam.getRteToClipMatrix3();
    const ndcX = m[0]! * 10 + m[3]! * 0 + m[6]!;
    const ndcY = m[1]! * 10 + m[4]! * 0 + m[7]!;
    expect(ndcX).toBeCloseTo(0, 5);
    expect(ndcY).toBeCloseTo(20 / 300, 5);
  });

  it('fits landscape extents and zooms screen windows accurately at 45° and 90° without clipping or scale blowup', () => {
    const cam90 = new CadCamera();
    cam90.setViewport(800, 400, 1);
    cam90.setRotationRad(Math.PI / 2);
    // Landscape drawing 2000x400 rotated 90 deg becomes 400x2000 on screen -> must fit height 400!
    cam90.fitExtents([0, 0, 2000, 400], 0.08);
    for (const [wx, wy] of [
      [0, 0],
      [2000, 0],
      [2000, 400],
      [0, 400],
    ] as const) {
      const [sx, sy] = cam90.worldToScreen(wx, wy);
      expect(sx).toBeGreaterThanOrEqual(0);
      expect(sx).toBeLessThanOrEqual(800);
      expect(sy).toBeGreaterThanOrEqual(0);
      expect(sy).toBeLessThanOrEqual(400);
    }

    // zoomToScreenWindow at 45 deg must scale by screen ratio (~3.84x), never blow up to MAX_SCALE!
    const cam45 = new CadCamera();
    cam45.setViewport(800, 400, 1);
    cam45.setRotationRad(Math.PI / 4);
    cam45.scale = 1.0;
    const expectedCenter = cam45.screenToWorld(300, 200);
    cam45.zoomToScreenWindow(200, 150, 400, 250);
    expect(cam45.scale).toBeCloseTo(4 * 0.96, 5);
    expect(cam45.centerX).toBeCloseTo(expectedCenter.x, 5);
    expect(cam45.centerY).toBeCloseTo(expectedCenter.y, 5);
  });

  it('composes baseCamera.rotationRad into computeAlignedRteToClipMatrix3 and uses 4 rotated corners for TileStreamer & mapCameraViewportToSheetRteRect', () => {
    const cam = new CadCamera();
    cam.setViewport(800, 400, 1);
    cam.setOrigin([100, 200]);
    cam.centerX = 100;
    cam.centerY = 200;
    cam.scale = 1;
    cam.setRotationRad(Math.PI / 2);

    // Sheet A (identity alignment) matrix must match cam.getRteToClipMatrix3() element-for-element!
    const direct = cam.getRteToClipMatrix3();
    const matA = computeAlignedRteToClipMatrix3(cam, [100, 200], [100, 200], createIdentityAlignment());
    for (let i = 0; i < 9; i += 1) {
      expect(matA[i]).toBeCloseTo(direct[i]!, 5);
    }

    // Sheet B aligned with translation (+50, 0) maps local RTE (0, 0) to Sheet A RTE (50, 0) -> same NDC!
    const matB = computeAlignedRteToClipMatrix3(cam, [100, 200], [100, 200], {
      scale: 1,
      rotationRad: 0,
      translationWcs: [50, 0],
    });
    const ndcAx = matA[0]! * 50 + matA[3]! * 0 + matA[6]!;
    const ndcAy = matA[1]! * 50 + matA[4]! * 0 + matA[7]!;
    const ndcBx = matB[0]! * 0 + matB[3]! * 0 + matB[6]!;
    const ndcBy = matB[1]! * 0 + matB[4]! * 0 + matB[7]!;
    expect(ndcBx).toBeCloseTo(ndcAx, 5);
    expect(ndcBy).toBeCloseTo(ndcAy, 5);

    // At 90 deg on 800x400 (scale=1), visible world span is X: [100±200], Y: [200±400] (NOT X±400, Y±200!).
    const visBbox = cam.getVisibleWorldBbox();
    expect(visBbox[0]).toBeCloseTo(-100, 4);
    expect(visBbox[2]).toBeCloseTo(300, 4);
    expect(visBbox[1]).toBeCloseTo(-200, 4);
    expect(visBbox[3]).toBeCloseTo(600, 4);

    // mapCameraViewportToSheetRteRect must include Y=+350 (visible when rotated 90 deg, outside unrotated halfH=200).
    const rteRect = mapCameraViewportToSheetRteRect(cam, [100, 200], createIdentityAlignment());
    expect(rteRect[3]).toBeGreaterThan(350);

    // TileStreamer.updateViewport must enqueue tile 7 (Y=[300..360], visible at 90 deg)
    // and NOT enqueue tile 8 (X=[300..360], visible only at 0 deg on 800x400).
    const requested: string[] = [];
    const streamer = new TileStreamer({
      sceneKey: 'rot-90-scene',
      client: {
        fetchTileXcf: (url: string) => {
          requested.push(url);
          return new Promise<ArrayBuffer>(() => {});
        },
      },
      workerBridge: {
        mountTile: async () => {
          throw new Error('unused');
        },
      },
      onTileReady: () => {},
      tiles: [
        {
          tileId: 7,
          bboxRte: [-50, 300, 50, 360],
          tileUrl: 'tile-7',
          etagXxh3Hex: '0000000000000007',
          hilbertCode: 7,
        },
        {
          tileId: 8,
          bboxRte: [300, -50, 360, 50],
          tileUrl: 'tile-8',
          etagXxh3Hex: '0000000000000008',
          hilbertCode: 8,
        },
      ],
    });
    streamer.updateViewport(cam);
    expect(requested).toContain('tile-7');
    expect(requested).not.toContain('tile-8');
    streamer.dispose();
  });

  it('bounds all 4 projected WCS corners in cropCanvasesForBboxToPng under 45° camera rotation', async () => {
    const drawImageCalls: number[][] = [];
    const origDocument = globalThis.document;
    (globalThis as unknown as { document: unknown }).document = {
      createElement: () => ({
        width: 0,
        height: 0,
        getContext: () => ({
          clearRect: () => {},
          drawImage: (_img: unknown, ...nums: number[]) => {
            drawImageCalls.push(nums);
          },
        }),
        toBlob: (cb: (b: Blob | null) => void) => cb(new Blob(['png'], { type: 'image/png' })),
      }),
    };

    try {
      const cam = new CadCamera();
      cam.setViewport(800, 600, 1);
      cam.setOrigin([0, 0]);
      cam.centerX = 0;
      cam.centerY = 0;
      cam.scale = 1;
      cam.setRotationRad(Math.PI / 4);

      const fakeWebgl = { width: 800, height: 600 } as unknown as HTMLCanvasElement;

      // Case A: Only corner (180, 180) enters the viewport (sy ≈ +45.4), while (180, 450) and (450, 180)
      // are both offscreen above (sy ≈ -145.5). 4-corner projection must NOT falsely return null!
      const partialBlob = await cropCanvasesForBboxToPng(fakeWebgl, null, cam, [180, 180, 450, 450]);
      expect(partialBlob).not.toBeNull();

      // Case B: Centered square [-100, -100, 100, 100] at 45° has rawTL/rawBR on the same horizontal line (sy=300),
      // so 4-corner padded height must span > 350 px (2 * 135 * sqrt(2) ≈ 381.8 px), NOT collapse to minCropPx=64!
      drawImageCalls.length = 0;
      const centeredBlob = await cropCanvasesForBboxToPng(fakeWebgl, null, cam, [-100, -100, 100, 100]);
      expect(centeredBlob).not.toBeNull();
      expect(drawImageCalls.length).toBe(1);
      const ih = drawImageCalls[0]![3]!;
      expect(ih).toBeGreaterThan(350);
    } finally {
      (globalThis as unknown as { document: unknown }).document = origDocument;
    }
  });
});
