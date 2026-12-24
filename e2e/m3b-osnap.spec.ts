import { expect, test, type Page } from '@playwright/test';

/**
 * Builds an ASCII DXF exercising all M3b analytic chunks & 7-level WASM OSnap cases:
 * - `WALL` baseline `(0,0)-(200,0)` for endpoint, midpoint, nearest, and perpendicular (`Alt+Click`)
 * - `AXIS` patterned `DASHED` crossing lines `(10,60)-(90,60)` & `(34,15)-(34,78)` -> `SEG0` intersection `(34,60)`
 * - `WALL` wide `LWPOLYLINE` (`const_width = 6.0`) `(10,105)-(90,105)` -> `SEG0` centerline endpoint/midpoint
 * - `ARC_BLK` mirrored `INSERT` (`sx = -1, sy = 1`) at `(150,60)` with `R = 24` `[0..90 deg]` arc -> world `[90..180 deg]`
 * - `ARC_BLK` full `CIRCLE` at `(155,25)` `R = 15` -> center & 4 quadrants
 * - `HIDDEN_SNAP` isolated line `(110,105)-(180,105)` -> hidden-layer snap filtering
 */
function buildM3bOsnapDxf(): Buffer {
  const lines = [
    '0', 'SECTION',
    '2', 'HEADER',
    '9', '$ACADVER', '1', 'AC1015',
    '9', '$INSUNITS', '70', '4',
    '0', 'ENDSEC',
    '0', 'SECTION',
    '2', 'TABLES',
    '0', 'TABLE',
    '2', 'LAYER',
    '70', '5',
    '0', 'LAYER', '2', '0', '70', '0', '62', '7', '6', 'CONTINUOUS',
    '0', 'LAYER', '2', 'WALL', '70', '0', '62', '3', '6', 'CONTINUOUS',
    '0', 'LAYER', '2', 'AXIS', '70', '0', '62', '1', '6', 'DASHED',
    '0', 'LAYER', '2', 'ARC_BLK', '70', '0', '62', '5', '6', 'CONTINUOUS',
    '0', 'LAYER', '2', 'HIDDEN_SNAP', '70', '0', '62', '6', '6', 'CONTINUOUS',
    '0', 'ENDTAB',
    '0', 'ENDSEC',
    '0', 'SECTION',
    '2', 'BLOCKS',
    '0', 'BLOCK',
    '8', 'ARC_BLK',
    '2', 'MIRROR_ARC_BLK',
    '70', '0',
    '10', '0.0', '20', '0.0', '30', '0.0',
    '3', 'MIRROR_ARC_BLK',
    '0', 'ARC',
    '8', 'ARC_BLK',
    '10', '0.0', '20', '0.0', '30', '0.0',
    '40', '24.0',
    '50', '0.0',
    '51', '90.0',
    '0', 'ENDBLK',
    '0', 'ENDSEC',
    '0', 'SECTION',
    '2', 'ENTITIES',
    // Baseline on WALL: (0,0) -> (200,0)
    '0', 'LINE',
    '8', 'WALL',
    '10', '0.0', '20', '0.0', '30', '0.0',
    '11', '200.0', '21', '0.0', '31', '0.0',
    // Patterned DASHED crossing axes on AXIS -> intersection at (34, 60)
    '0', 'LINE',
    '8', 'AXIS',
    '6', 'DASHED',
    '10', '10.0', '20', '60.0', '30', '0.0',
    '11', '90.0', '21', '60.0', '31', '0.0',
    '0', 'LINE',
    '8', 'AXIS',
    '6', 'DASHED',
    '10', '34.0', '20', '15.0', '30', '0.0',
    '11', '34.0', '21', '78.0', '31', '0.0',
    // Wide LWPOLYLINE (const_width = 6.0) -> SEG0 centerline (10,105)-(90,105)
    '0', 'LWPOLYLINE',
    '8', 'WALL',
    '90', '2',
    '70', '0',
    '43', '6.0',
    '10', '10.0', '20', '105.0',
    '10', '90.0', '20', '105.0',
    // Mirrored INSERT (sx = -1, sy = 1) at (150, 60) -> world arc [90..180 deg], R = 24
    '0', 'INSERT',
    '8', 'ARC_BLK',
    '2', 'MIRROR_ARC_BLK',
    '10', '150.0', '20', '60.0', '30', '0.0',
    '41', '-1.0', '42', '1.0', '43', '1.0',
    '50', '0.0',
    // Full CIRCLE at (155, 25), R = 15 -> center & quadrants
    '0', 'CIRCLE',
    '8', 'ARC_BLK',
    '10', '155.0', '20', '25.0', '30', '0.0',
    '40', '15.0',
    // Isolated segment on HIDDEN_SNAP layer: (110,105)-(180,105)
    '0', 'LINE',
    '8', 'HIDDEN_SNAP',
    '10', '110.0', '20', '105.0', '30', '0.0',
    '11', '180.0', '21', '105.0', '31', '0.0',
    '0', 'ENDSEC',
    '0', 'EOF',
  ];
  return Buffer.from(lines.join('\r\n') + '\r\n', 'utf8');
}

async function uploadBuffer(page: Page, name: string, buffer: Buffer): Promise<void> {
  await page.getByTestId('file-input').setInputFiles({
    name,
    mimeType: 'application/octet-stream',
    buffer,
  });
}

function parseCoordReadout(text: string): { x: number; y: number } {
  const m = text.match(/X\s*(-?\d+(?:\.\d+)?)\s*·\s*Y\s*(-?\d+(?:\.\d+)?)/);
  if (!m) {
    throw new Error(`Unable to parse coord-readout: "${text}"`);
  }
  return { x: Number(m[1]), y: Number(m[2]) };
}

/**
 * Calibrates exact world -> screen transform through pure user mouse hover
 * with OSnap temporarily paused (zero test-only production hooks).
 */
async function calibrateWorldToScreen(
  page: Page,
): Promise<(wx: number, wy: number) => { sx: number; sy: number }> {
  const toggleBtn = page.getByTestId('btn-osnap-toggle');
  const wasEnabled = (await toggleBtn.getAttribute('aria-pressed')) === 'true';
  if (wasEnabled) {
    await page.keyboard.press('F3');
    await expect(toggleBtn).toHaveAttribute('aria-pressed', 'false');
  }

  const box = (await page.getByTestId('cad-canvas').boundingBox())!;
  const p1 = { sx: box.x + 320, sy: box.y + 260 };
  const p2 = { sx: box.x + 620, sy: box.y + 420 };

  await page.mouse.move(p1.sx, p1.sy);
  await expect(page.getByTestId('coord-readout')).not.toHaveText(/X --/);
  const w1 = parseCoordReadout((await page.getByTestId('coord-readout').textContent()) ?? '');

  await page.mouse.move(p2.sx, p2.sy);
  const w2 = parseCoordReadout((await page.getByTestId('coord-readout').textContent()) ?? '');

  if (wasEnabled) {
    await page.keyboard.press('F3');
    await expect(toggleBtn).toHaveAttribute('aria-pressed', 'true');
  }

  const scaleX = (p2.sx - p1.sx) / (w2.x - w1.x);
  const scaleY = (p2.sy - p1.sy) / (w2.y - w1.y);
  return (wx: number, wy: number) => ({
    sx: p1.sx + (wx - w1.x) * scaleX,
    sy: p1.sy + (wy - w1.y) * scaleY,
  });
}

async function countNonZeroCanvasPixels(page: Page, testId: string): Promise<number> {
  return page.getByTestId(testId).evaluate((el) => {
    const canvas = el as HTMLCanvasElement;
    const ctx = canvas.getContext('2d');
    if (!ctx || canvas.width === 0 || canvas.height === 0) return 0;
    const data = ctx.getImageData(0, 0, canvas.width, canvas.height).data;
    let nonZero = 0;
    for (let i = 3; i < data.length; i += 4) {
      if (data[i]! > 0) nonZero += 1;
    }
    return nonZero;
  });
}

test.describe('xCAD M3b 7-Level WASM OSnap & Analytic XCF E2E', () => {
  test('1. Verifies all 7 snap modes (endpoint, midpoint, center, quadrant, dashed SEG0 intersection, wide polyline SEG0, mirrored ARC0, perpendicular, nearest) and reticle canvas drawing', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    await page.goto('/');
    await uploadBuffer(page, 'm3b_osnap_fixture.dxf', buildM3bOsnapDxf());
    await expect(page.getByTestId('loading-indicator')).toHaveCount(0);
    await expect(page.getByTestId('btn-layout-switcher')).toBeVisible();
    await expect(page.getByTestId('left-tool-rail').locator('button')).toHaveCount(8);

    const toScreen = await calibrateWorldToScreen(page);
    const snapCanvas = page.getByTestId('snap-reticle-canvas');
    const toggleBtn = page.getByTestId('btn-osnap-toggle');
    const snapCapsule = page.getByTestId('snap-control-capsule');
    const mainEl = page.locator('main');
    const cadCanvas = page.getByTestId('cad-canvas');

    // Unified Global Default-ON OSnap in Pan mode: amber focus visual (zero armed-dot), live reticle, grab cursor
    await expect(snapCanvas).toHaveAttribute('data-snap-picking-active', 'true');
    await expect(toggleBtn).toHaveAttribute('aria-pressed', 'true');
    await expect(toggleBtn).toHaveAttribute('data-active-tone', 'focus');
    await expect(toggleBtn).toHaveAttribute('aria-label', /已开启 5 项/);
    await expect(page.getByTestId('osnap-armed-dot')).toHaveCount(0);
    expect(await mainEl.evaluate((el) => getComputedStyle(el).cursor)).toBe('grab');
    expect(await cadCanvas.evaluate((el) => getComputedStyle(el).cursor)).toBe('grab');

    const panOrigin = toScreen(0.4, 0.3);
    await page.mouse.move(panOrigin.sx, panOrigin.sy);
    await expect(snapCanvas).toHaveAttribute('data-snap-kind', 'endpoint');
    expect(await countNonZeroCanvasPixels(page, 'snap-reticle-canvas')).toBeGreaterThan(20);

    // Active pan drag switches both <main> & <canvas> to grabbing and temporarily pauses OSnap; release resumes grab + OSnap
    await page.mouse.down();
    await expect(snapCanvas).toHaveAttribute('data-snap-picking-active', 'false');
    expect(await mainEl.evaluate((el) => getComputedStyle(el).cursor)).toBe('grabbing');
    expect(await cadCanvas.evaluate((el) => getComputedStyle(el).cursor)).toBe('grabbing');
    await page.mouse.up();
    await expect(snapCanvas).toHaveAttribute('data-snap-picking-active', 'true');
    expect(await mainEl.evaluate((el) => getComputedStyle(el).cursor)).toBe('grab');
    expect(await cadCanvas.evaluate((el) => getComputedStyle(el).cursor)).toBe('grab');

    // 0.0 px width stability on SnapControlCapsule between ON and OFF (F3 toggle)
    const widthOn = (await snapCapsule.boundingBox())!.width;
    await page.keyboard.press('F3');
    await expect(toggleBtn).toHaveAttribute('aria-pressed', 'false');
    await expect(snapCanvas).toHaveAttribute('data-snap-picking-active', 'false');
    await expect(snapCanvas).toHaveAttribute('data-snap-kind', '');
    const widthOff = (await snapCapsule.boundingBox())!.width;
    expect(Math.abs(widthOn - widthOff)).toBeLessThanOrEqual(0.5);
    // Re-enable OSnap via F3
    await page.keyboard.press('F3');
    await expect(toggleBtn).toHaveAttribute('aria-pressed', 'true');
    await expect(toggleBtn).toHaveAttribute('data-active-tone', 'focus');
    await expect(snapCanvas).toHaveAttribute('data-snap-picking-active', 'true');

    // Enter Measure mode (`M`): cursor switches to crosshair while OSnap stays unified ON
    await page.keyboard.press('m');
    await expect(page.getByTestId('measure-tool-subpanel')).toBeVisible();
    await expect(snapCanvas).toHaveAttribute('data-snap-picking-active', 'true');
    expect(await mainEl.evaluate((el) => getComputedStyle(el).cursor)).toBe('crosshair');
    expect(await cadCanvas.evaluate((el) => getComputedStyle(el).cursor)).toBe('crosshair');
    // Closing left sub-panel via × exits Measure mode back to 平移 while keeping unified OSnap ON
    await page.getByTestId('btn-measure-subpanel-collapse').click();
    await expect(page.getByTestId('measure-tool-subpanel')).toHaveCount(0);
    await expect(page.getByTestId('tool-pan')).toHaveAttribute('aria-pressed', 'true');
    await expect(snapCanvas).toHaveAttribute('data-snap-picking-active', 'true');
    await expect(toggleBtn).toHaveAttribute('data-active-tone', 'focus');
    // Re-enter Measure mode (`M`) and click active 测量 rail button to fold sub-panel while keeping Measure + OSnap active
    await page.keyboard.press('m');
    await expect(page.getByTestId('measure-tool-subpanel')).toBeVisible();
    await page.getByTestId('tool-measure').click();
    await expect(page.getByTestId('measure-tool-subpanel')).toHaveCount(0);
    await expect(snapCanvas).toHaveAttribute('data-snap-picking-active', 'true');

    const hoverAndExpectSnap = async (
      wx: number,
      wy: number,
      expectedKind: string,
      expectedX: number,
      expectedY: number,
      tol = 0.08,
    ) => {
      const { sx, sy } = toScreen(wx, wy);
      await page.mouse.move(sx, sy);
      await expect(snapCanvas).toHaveAttribute('data-snap-kind', expectedKind);
      const snapX = Number(await snapCanvas.getAttribute('data-snap-x'));
      const snapY = Number(await snapCanvas.getAttribute('data-snap-y'));
      expect(Math.abs(snapX - expectedX)).toBeLessThanOrEqual(tol);
      expect(Math.abs(snapY - expectedY)).toBeLessThanOrEqual(tol);
      expect(await countNonZeroCanvasPixels(page, 'snap-reticle-canvas')).toBeGreaterThan(20);
    };

    // 1. Endpoint on baseline (0, 0) (reticle + badge drawn on canvas; bottom bar stays clean)
    await hoverAndExpectSnap(0.4, 0.3, 'endpoint', 0, 0);
    await expect(page.getByTestId('snap-kind-badge')).toHaveCount(0);

    // 2. Midpoint on baseline (100, 0)
    await hoverAndExpectSnap(100.2, 0.2, 'midpoint', 100, 0);

    // 3. Wide LWPOLYLINE (const_width=6.0) SEG0 centerline endpoint (10,105) & midpoint (50,105)
    await hoverAndExpectSnap(10.2, 105.2, 'endpoint', 10, 105);
    await hoverAndExpectSnap(50.2, 105.1, 'midpoint', 50, 105);

    // 4. Patterned DASHED crossing axes -> SEG0 logical intersection at (34, 60)
    await hoverAndExpectSnap(34.2, 60.2, 'intersection', 34, 60);

    // 5. Mirrored INSERT (sx=-1, sy=1) ARC0: center (150,60), mirrored endpoint (126,60), mirrored midpoint (~133.0294, 76.9706)
    await hoverAndExpectSnap(150.2, 60.2, 'center', 150, 60);
    await hoverAndExpectSnap(126.2, 60.2, 'endpoint', 126, 60);
    const mirrorMidX = 150 - 24 * Math.SQRT1_2;
    const mirrorMidY = 60 + 24 * Math.SQRT1_2;
    await hoverAndExpectSnap(mirrorMidX + 0.2, mirrorMidY - 0.2, 'midpoint', mirrorMidX, mirrorMidY);

    // Enable all 7 modes (default is 5/7 precision keypoints: quadrant & nearest off) to test quadrant + nearest
    await page.getByTestId('btn-osnap-settings').click();
    await expect(page.getByTestId('osnap-active-count')).toHaveCount(0);
    await expect(page.getByTestId('btn-osnap-toggle')).toHaveAttribute('aria-label', /已开启 5 项/);
    await expect(page.getByTestId('osnap-mode-quadrant')).not.toBeChecked();
    await expect(page.getByTestId('osnap-mode-nearest')).not.toBeChecked();
    await page.getByTestId('btn-osnap-select-all').click();
    await expect(page.getByTestId('btn-osnap-toggle')).toHaveAttribute('aria-label', /已开启 7 项/);
    await expect(page.getByTestId('osnap-mode-quadrant')).toBeChecked();
    await expect(page.getByTestId('osnap-mode-nearest')).toBeChecked();
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('snap-settings-panel')).toHaveCount(0);

    // 6. Full CIRCLE quadrants at (170, 25) and (155, 40) + center (155, 25)
    await hoverAndExpectSnap(170.2, 25.1, 'quadrant', 170, 25);
    await hoverAndExpectSnap(155.1, 40.2, 'quadrant', 155, 40);
    await hoverAndExpectSnap(155.1, 25.1, 'center', 155, 25);

    // 7. Nearest on baseline at (25, 0) away from endpoints/midpoint
    await hoverAndExpectSnap(25, 0.3, 'nearest', 25, 0, 0.6);

    // 8. Perpendicular foot via Alt+Click inside Measure mode: sets reference base point at (60, 35) WITHOUT dropping a measurement vertex
    const refPt = toScreen(60, 35);
    await page.mouse.move(refPt.sx, refPt.sy);
    await page.keyboard.down('Alt');
    await page.mouse.click(refPt.sx, refPt.sy);
    await page.keyboard.up('Alt');
    await expect(snapCanvas).toHaveAttribute('data-snap-base', /,/);
    await expect(page.getByTestId('btn-osnap-clear-base-pill')).toBeVisible();

    await hoverAndExpectSnap(60.2, 0.2, 'perpendicular', 60, 0, 0.6);
    await expect(page.getByTestId('measure-draft-readout')).toHaveCount(0);
    await expect(page.getByTestId('measure-callout-primary')).toHaveCount(0);

    // Capture full-window screenshot when requested for visual verification (reticle + popover visible)
    const screenshotPath = process.env.XCAD_M3B_SCREENSHOT_PATH?.trim();
    if (screenshotPath) {
      await page.getByTestId('btn-osnap-settings').click();
      await expect(page.getByTestId('snap-settings-panel')).toBeVisible();
      // Hover an unobstructed left-half snap target on the AXIS crossing so the amber reticle + badge remain fully clear of the bottom-anchored osnap-popover
      await hoverAndExpectSnap(34.2, 60.2, 'intersection', 34, 60);
      await page.screenshot({ path: screenshotPath, fullPage: false });
      await page.keyboard.press('Escape');
      await expect(page.getByTestId('snap-settings-panel')).toHaveCount(0);
    }

    // Persistent closed-capsule `基准 ×` pill clears the perpendicular base point in 1 click
    await page.getByTestId('btn-osnap-clear-base-pill').click();
    await expect(snapCanvas).toHaveAttribute('data-snap-base', '');
    await expect(page.getByTestId('btn-osnap-clear-base-pill')).toHaveCount(0);

    expect(pageErrors).toEqual([]);
  });

  test('2. Verifies hidden layer snap filtering, F3 toggle, OSnap popover mode/aperture controls, and 390x844 mobile zero-overflow', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    await page.goto('/');
    await uploadBuffer(page, 'm3b_osnap_controls.dxf', buildM3bOsnapDxf());
    await expect(page.getByTestId('loading-indicator')).toHaveCount(0);

    const toScreen = await calibrateWorldToScreen(page);
    const snapCanvas = page.getByTestId('snap-reticle-canvas');

    // Activate Measure mode (`M`) so precision snapping is awake during interactive verification
    await page.keyboard.press('m');
    await expect(page.getByTestId('measure-tool-subpanel')).toBeVisible();
    await expect(snapCanvas).toHaveAttribute('data-snap-picking-active', 'true');

    // Confirm HIDDEN_SNAP endpoint (110, 105) snaps while visible
    const hiddenPt = toScreen(110, 105);
    await page.mouse.move(hiddenPt.sx, hiddenPt.sy);
    await expect(snapCanvas).toHaveAttribute('data-snap-kind', 'endpoint');

    // Open LayerPanel and turn OFF HIDDEN_SNAP -> snap MUST disappear!
    await page.getByTestId('btn-layer-manager').click();
    await expect(page.getByTestId('layer-panel')).toBeVisible();
    await page.getByTestId('layer-toggle-HIDDEN_SNAP').click();

    await page.mouse.move(hiddenPt.sx + 0.5, hiddenPt.sy + 0.5);
    await expect(snapCanvas).toHaveAttribute('data-snap-kind', '');

    // Turn HIDDEN_SNAP back ON -> snap MUST return!
    await page.getByTestId('layer-toggle-HIDDEN_SNAP').click();
    await page.mouse.move(hiddenPt.sx, hiddenPt.sy);
    await expect(snapCanvas).toHaveAttribute('data-snap-kind', 'endpoint');
    await page.getByTestId('layers-close').click();

    // F3 disables OSnap globally -> reticle clears
    const originPt = toScreen(0, 0);
    await page.mouse.move(originPt.sx, originPt.sy);
    await expect(snapCanvas).toHaveAttribute('data-snap-kind', 'endpoint');

    await page.keyboard.press('F3');
    await expect(page.getByTestId('btn-osnap-toggle')).toHaveAttribute('aria-pressed', 'false');
    await expect(snapCanvas).toHaveAttribute('data-snap-kind', '');
    await page.mouse.move(originPt.sx + 0.5, originPt.sy + 0.5);
    await expect(snapCanvas).toHaveAttribute('data-snap-kind', '');

    // F3 re-enables OSnap -> endpoint returns
    await page.keyboard.press('F3');
    await expect(page.getByTestId('btn-osnap-toggle')).toHaveAttribute('aria-pressed', 'true');
    await page.mouse.move(originPt.sx, originPt.sy);
    await expect(snapCanvas).toHaveAttribute('data-snap-kind', 'endpoint');

    // Snap settings upward popover anchored above SnapControlCapsule (coexists with LayerPanel)
    await page.getByTestId('btn-layer-manager').click();
    await expect(page.getByTestId('layer-panel')).toBeVisible();
    await page.getByTestId('btn-osnap-settings').click();
    await expect(page.getByTestId('osnap-popover')).toBeVisible();
    await expect(page.getByTestId('snap-settings-panel')).toBeVisible();
    await expect(page.getByTestId('layer-panel')).toBeVisible();
    const capsuleBox = await page.getByTestId('snap-control-capsule').boundingBox();
    const popoverBox = await page.getByTestId('osnap-popover').boundingBox();
    expect(capsuleBox).not.toBeNull();
    expect(popoverBox).not.toBeNull();
    expect(popoverBox!.y + popoverBox!.height).toBeLessThanOrEqual(capsuleBox!.y + 2);
    await expect(page.getByTestId('osnap-active-count')).toHaveCount(0);
    await expect(page.getByTestId('snap-tooltip-switch')).toHaveCount(0);
    await expect(page.getByTestId('osnap-aperture-preview')).toHaveCount(0);
    await expect(page.getByTestId('btn-osnap-toggle')).toHaveAttribute('aria-label', /已开启 5 项/);
    await expect(page.getByTestId('osnap-mode-endpoint')).toBeChecked();
    await expect(page.getByTestId('osnap-mode-nearest')).not.toBeChecked();
    await page.getByTestId('btn-osnap-select-all').click();
    await expect(page.getByTestId('btn-osnap-toggle')).toHaveAttribute('aria-label', /已开启 7 项/);
    await expect(page.getByTestId('osnap-mode-nearest')).toBeChecked();

    // Disable endpoint -> hovering (0,0) falls back to nearest
    await page.getByTestId('osnap-mode-endpoint').uncheck();
    await expect(page.getByTestId('btn-osnap-toggle')).toHaveAttribute('aria-label', /已开启 6 项/);
    await expect(page.getByTestId('osnap-mode-endpoint')).not.toBeChecked();
    await page.mouse.move(originPt.sx, originPt.sy);
    await expect(snapCanvas).toHaveAttribute('data-snap-kind', 'nearest');

    // Adjust aperture to 18 px
    await page.getByTestId('osnap-aperture-slider').fill('18');
    await expect(page.getByTestId('osnap-aperture-readout')).toHaveText('18 px');

    // Restore all modes & close via Escape -> restores focus to trigger while LayerPanel remains open
    await page.getByTestId('btn-osnap-select-all').click();
    await expect(page.getByTestId('btn-osnap-toggle')).toHaveAttribute('aria-label', /已开启 7 项/);
    await expect(page.getByTestId('osnap-mode-endpoint')).toBeChecked();
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('snap-settings-panel')).toHaveCount(0);
    await expect(page.getByTestId('btn-osnap-settings')).toBeFocused();
    await expect(page.getByTestId('layer-panel')).toBeVisible();
    await page.getByTestId('layers-close').click();

    // 390x844 mobile viewport zero horizontal overflow with bottom status + OSnap capsule
    await page.setViewportSize({ width: 390, height: 844 });
    const overflow = await page.evaluate(
      () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
    );
    expect(overflow).toBeLessThanOrEqual(1);
    const rowBox = await page.getByTestId('bottom-status-row').boundingBox();
    expect(rowBox).not.toBeNull();
    expect(rowBox!.x).toBeGreaterThanOrEqual(0);
    expect(rowBox!.x + rowBox!.width).toBeLessThanOrEqual(391);

    expect(pageErrors).toEqual([]);
  });
});
