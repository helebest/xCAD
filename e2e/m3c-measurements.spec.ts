import { expect, test, type Page } from '@playwright/test';

/**
 * Builds a Model-Space ASCII DXF (`$INSUNITS = 4`, mm) exercising M-01..M-06 & M-08:
 * - Closed `LWPOLYLINE` rectangle `(0,0)-(120,0)-(120,60)-(0,60)` -> `120 mm` length, `180 mm` L-polyline, `7200 mm²` 1-click ring area
 * - Crossing lines `(0,90)-(80,90)` and `(0,90)-(60,150)` -> exact `45.00°` 2-line angle
 * - Parallel line `(0,120)-(80,120)` -> exact `0.00°（平行）` parallel guard with `(0,90)-(80,90)`
 * - Analytic `ARC` center `(180,115)`, `R = 30`, `[0..90 deg]` -> exact `47.12 mm` (`15*pi`) arc length
 * - Closed `HATCH` with outer box `(150,0)-(230,60)` and inner hole `(175,15)-(205,45)` -> `3900.00 mm²` hole-aware ring area
 */
function buildM3cModelDxf(): Buffer {
  const lines = [
    '0', 'SECTION',
    '2', 'HEADER',
    '9', '$ACADVER', '1', 'AC1015',
    '9', '$INSUNITS', '70', '4',
    '9', '$MEASUREMENT', '70', '1',
    '0', 'ENDSEC',
    '0', 'SECTION',
    '2', 'TABLES',
    '0', 'TABLE',
    '2', 'LAYER',
    '70', '4',
    '0', 'LAYER', '2', '0', '70', '0', '62', '7', '6', 'CONTINUOUS',
    '0', 'LAYER', '2', 'FRAME', '70', '0', '62', '3', '6', 'CONTINUOUS',
    '0', 'LAYER', '2', 'ANGLES', '70', '0', '62', '1', '6', 'CONTINUOUS',
    '0', 'LAYER', '2', 'ARCS', '70', '0', '62', '5', '6', 'CONTINUOUS',
    '0', 'ENDTAB',
    '0', 'ENDSEC',
    '0', 'SECTION',
    '2', 'ENTITIES',
    // Closed LWPOLYLINE rectangle 120 x 60 at (0,0)-(120,60)
    '0', 'LWPOLYLINE',
    '8', 'FRAME',
    '90', '4',
    '70', '1',
    '10', '0.0', '20', '0.0',
    '10', '120.0', '20', '0.0',
    '10', '120.0', '20', '60.0',
    '10', '0.0', '20', '60.0',
    // Unobstructed closed LWPOLYLINE 60 x 50 at (140,10)-(200,60) -> exact 3000.00 mm^2 polygon area via endpoint OSnap
    '0', 'LWPOLYLINE',
    '8', 'FRAME',
    '90', '4',
    '70', '1',
    '10', '140.0', '20', '10.0',
    '10', '200.0', '20', '10.0',
    '10', '200.0', '20', '60.0',
    '10', '140.0', '20', '60.0',
    // HATCH with outer rectangle (150,0)-(230,60) [80x60=4800] and hole (175,15)-(205,45) [30x30=900] -> 3900 mm^2
    '0', 'HATCH',
    '8', 'FRAME',
    '2', 'SOLID',
    '70', '1',
    '71', '0',
    '91', '2',
    // Loop 1: outer polyline boundary
    '92', '2',
    '72', '0',
    '73', '1',
    '93', '4',
    '10', '150.0', '20', '0.0',
    '10', '230.0', '20', '0.0',
    '10', '230.0', '20', '60.0',
    '10', '150.0', '20', '60.0',
    '97', '0',
    // Loop 2: inner hole polyline boundary
    '92', '2',
    '72', '0',
    '73', '1',
    '93', '4',
    '10', '175.0', '20', '15.0',
    '10', '205.0', '20', '15.0',
    '10', '205.0', '20', '45.0',
    '10', '175.0', '20', '45.0',
    '97', '0',
    '75', '0',
    '76', '1',
    '98', '0',
    // Horizontal base line for angle (0,90)-(80,90)
    '0', 'LINE',
    '8', 'ANGLES',
    '10', '0.0', '20', '90.0', '30', '0.0',
    '11', '80.0', '21', '90.0', '31', '0.0',
    // 45-deg line from (0,90)-(60,150)
    '0', 'LINE',
    '8', 'ANGLES',
    '10', '0.0', '20', '90.0', '30', '0.0',
    '11', '60.0', '21', '150.0', '31', '0.0',
    // Parallel horizontal line (0,120)-(80,120)
    '0', 'LINE',
    '8', 'ANGLES',
    '10', '0.0', '20', '120.0', '30', '0.0',
    '11', '80.0', '21', '120.0', '31', '0.0',
    // Analytic 90-deg ARC at (180,115), R = 30 -> L = 15*pi = 47.1239 mm
    '0', 'ARC',
    '8', 'ARCS',
    '10', '180.0', '20', '115.0', '30', '0.0',
    '40', '30.0',
    '50', '0.0',
    '51', '90.0',
    '0', 'ENDSEC',
    '0', 'EOF',
  ];
  return Buffer.from(lines.join('\r\n') + '\r\n', 'utf8');
}

/**
 * Builds a dual-layout DXF (Model + Paper Space) with a `1:100` `VPT0` viewport:
 * - Model Space (`67=0`): 5000 mm structural beam `(2500,2500)-(7500,2500)`
 * - Paper Space (`67=1`):
 *   - Overall paper viewport `id=1`
 *   - Active viewport `id=2`: center `(120,90)`, size `100 x 80` mm, view center `(5000,2500)`, view height `8000` mm -> exact `1:100` scale!
 *     The 5000 mm model beam projects to `(95,90)-(145,90)` (50 mm on paper, 5000 mm true scale!)
 *   - Paper-sheet titleblock scale bar `(20,20)-(120,20)` (100 mm at `1:1` Paper Space)
 */
function buildM3cPaperViewportDxf(): Buffer {
  const lines = [
    '0', 'SECTION',
    '2', 'HEADER',
    '9', '$ACADVER', '1', 'AC1015',
    '9', '$INSUNITS', '70', '4',
    '9', '$MEASUREMENT', '70', '1',
    '0', 'ENDSEC',
    '0', 'SECTION',
    '2', 'TABLES',
    '0', 'TABLE',
    '2', 'LAYER',
    '70', '2',
    '0', 'LAYER', '2', '0', '70', '0', '62', '7', '6', 'CONTINUOUS',
    '0', 'LAYER', '2', 'BEAM', '70', '0', '62', '3', '6', 'CONTINUOUS',
    '0', 'ENDTAB',
    '0', 'ENDSEC',
    '0', 'SECTION',
    '2', 'ENTITIES',
    // Model-space 5000 mm beam
    '0', 'LINE',
    '8', 'BEAM',
    '10', '2500.0', '20', '2500.0', '30', '0.0',
    '11', '7500.0', '21', '2500.0', '31', '0.0',
    // Paper-space border frame (0,0)-(240,160)
    '0', 'LWPOLYLINE',
    '67', '1',
    '8', '0',
    '90', '4',
    '70', '1',
    '10', '0.0', '20', '0.0',
    '10', '240.0', '20', '0.0',
    '10', '240.0', '20', '160.0',
    '10', '0.0', '20', '160.0',
    // Paper-space 100 mm titleblock bar at (20,20)-(120,20)
    '0', 'LINE',
    '67', '1',
    '8', '0',
    '10', '20.0', '20', '20.0', '30', '0.0',
    '11', '120.0', '21', '20.0', '31', '0.0',
    // Overall Paper Viewport (id=1, skipped during baking)
    '0', 'VIEWPORT',
    '67', '1',
    '68', '1',
    '69', '1',
    '10', '120.0', '20', '80.0',
    '40', '240.0', '41', '160.0',
    // Active 1:100 Model Viewport (id=2 -> VPT0 viewport_id=1)
    '0', 'VIEWPORT',
    '67', '1',
    '68', '2',
    '69', '2',
    '10', '120.0', '20', '90.0',
    '40', '100.0', '41', '80.0',
    '12', '5000.0', '22', '2500.0',
    '45', '8000.0',
    '51', '0.0',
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
 * Calibrates world -> screen mapping via pure pointer hover with OSnap & Measure mode off.
 */
async function calibrateWorldToScreen(
  page: Page,
): Promise<(wx: number, wy: number) => { sx: number; sy: number }> {
  const snapBtn = page.getByTestId('btn-osnap-toggle');
  const wasSnapEnabled = (await snapBtn.getAttribute('aria-pressed')) === 'true';
  if (wasSnapEnabled) {
    await page.keyboard.press('F3');
    await expect(snapBtn).toHaveAttribute('aria-pressed', 'false');
  }

  const box = (await page.getByTestId('cad-canvas').boundingBox())!;
  const p1 = { sx: box.x + 170, sy: box.y + box.height - 150 };
  const p2 = { sx: box.x + 310, sy: box.y + box.height - 230 };

  await page.mouse.move(p1.sx, p1.sy);
  await expect(page.getByTestId('coord-readout')).not.toHaveText(/X --/);
  const w1 = parseCoordReadout((await page.getByTestId('coord-readout').textContent()) ?? '');

  await page.mouse.move(p2.sx, p2.sy);
  const w2 = parseCoordReadout((await page.getByTestId('coord-readout').textContent()) ?? '');

  if (wasSnapEnabled) {
    await page.keyboard.press('F3');
    await expect(snapBtn).toHaveAttribute('aria-pressed', 'true');
  }

  const scaleX = (p2.sx - p1.sx) / (w2.x - w1.x);
  const scaleY = (p2.sy - p1.sy) / (w2.y - w1.y);
  return (wx: number, wy: number) => ({
    sx: p1.sx + (wx - w1.x) * scaleX,
    sy: p1.sy + (wy - w1.y) * scaleY,
  });
}

test.describe('xCAD M3c Precision Measurements & True-Scale Calibration E2E', () => {
  test('1. Verifies streamlined M-01..M-06 tools (single-segment length, 3-point angle, polygon area), lossless unit switching, callout drag, and canvas selection capsule + Delete key removal', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    await page.goto('/');
    await uploadBuffer(page, 'm3c_model_fixture.dxf', buildM3cModelDxf());
    await expect(page.getByTestId('loading-indicator')).toHaveCount(0);
    await expect(page.getByTestId('btn-layout-switcher')).toBeVisible();
    await expect(page.getByTestId('left-tool-rail').locator('button')).toHaveCount(8);

    let toScreen = await calibrateWorldToScreen(page);

    // Activate Measure tool via shortcut `M` -> left sub-panel opens, right ledger defaults CLOSED
    await page.keyboard.press('m');
    await expect(page.getByTestId('measure-tool-subpanel')).toBeVisible();
    await expect(page.getByTestId('measure-ledger-panel')).toHaveCount(0);
    await expect(page.getByTestId('tool-measure')).toHaveAttribute('aria-pressed', 'true');

    // Close sub-panel via × exits measurement mode back to 平移; clicking 测量 rail button re-enters
    await page.getByTestId('btn-measure-subpanel-collapse').click();
    await expect(page.getByTestId('measure-tool-subpanel')).toHaveCount(0);
    await expect(page.getByTestId('tool-pan')).toHaveAttribute('aria-pressed', 'true');
    await expect(page.getByTestId('tool-measure')).toHaveAttribute('aria-pressed', 'false');
    await page.getByTestId('tool-measure').click();
    await expect(page.getByTestId('measure-tool-subpanel')).toBeVisible();
    await expect(page.getByTestId('tool-measure')).toHaveAttribute('aria-pressed', 'true');

    const clickWorld = async (wx: number, wy: number) => {
      const { sx, sy } = toScreen(wx, wy);
      await page.mouse.move(sx, sy);
      await page.mouse.click(sx, sy);
    };

    // Length sub-mode toggle (单段 | 连续) is removed; default single-segment length hint is fixed
    await expect(page.getByTestId('measure-length-mode-single')).toHaveCount(0);
    await expect(page.getByTestId('measure-mode-polyline')).toHaveCount(0);
    await expect(page.getByTestId('measure-hint-text')).toContainText(
      '点击图纸两点，测量直线段净距',
    );

    // M-01: Single-segment Length (0,0) -> (120,0) = 120.00 mm (must NOT auto-open selection capsule on commit)
    await clickWorld(0, 0);
    await clickWorld(120, 0);
    await expect(page.locator('[data-measure-kind="length"]')).toHaveCount(1);
    const lengthCallout = page.locator('[data-measure-kind="length"]').first();
    await expect(lengthCallout.getByTestId('measure-callout-index')).toHaveText('M1');
    await expect(lengthCallout.getByTestId('measure-callout-primary')).toHaveText('120.00 mm');
    await expect(lengthCallout).toContainText('ΔX 120.00 mm · ΔY 0.00 mm · 角度 0.00°');
    await expect(page.getByTestId('measure-selection-capsule')).toHaveCount(0);

    // M-03 Mode A: Polygon vertex picking only (no 拾取 mode toggle) -> 60 x 50 rectangle (140,10)-(200,60) = 3000.00 mm²
    await page.getByTestId('measure-mode-area').click();
    await expect(page.getByTestId('measure-area-mode-polygon')).toHaveCount(0);
    await expect(page.getByTestId('measure-area-mode-ring')).toHaveCount(0);
    await expect(page.getByTestId('measure-hint-text')).toContainText(
      '依次拾取多边形顶点，双击或右键闭合计算面积',
    );
    await clickWorld(140, 10);
    await clickWorld(200, 10);
    await clickWorld(200, 60);
    await clickWorld(140, 60);
    await page.keyboard.press('Enter');
    await expect(page.locator('[data-measure-kind="area"]')).toHaveCount(1);
    await expect(page.locator('[data-measure-kind="area"]').first().getByTestId('measure-callout-index')).toHaveText('M2');
    await expect(page.locator('[data-measure-kind="area"]').first()).toContainText('3000.00 mm²');
    await expect(page.locator('[data-measure-kind="area"]').first()).toContainText('周长 220.00 mm');

    // M-03 Mode B: Manual self-intersecting bowtie polygon -> net area + 自交净面积 badge
    // Pause OSnap briefly so arbitrary interior vertices are picked cleanly (re-enabled before M-05)
    await page.keyboard.press('F3');
    await clickWorld(45, 10);
    await clickWorld(105, 50);
    await clickWorld(105, 10);
    await clickWorld(45, 50);
    await page.keyboard.press('Enter');
    await expect(page.locator('[data-measure-kind="area"]')).toHaveCount(2);
    await expect(page.locator('[data-measure-kind="area"]').nth(1)).toContainText('自交净面积');

    // Re-enable OSnap for exact M-04 3-point angle, M-06 arc, and M-05 coordinate picking
    await page.keyboard.press('F3');

    // M-04: Default three-point 90° angle on unobstructed corner (140,10) -> (200,10) & (140,60) (拾取 三点 | 两线 toggle removed)
    await page.getByTestId('measure-mode-angle').click();
    await expect(page.getByTestId('measure-angle-mode-three-point')).toHaveCount(0);
    await expect(page.getByTestId('measure-angle-mode-two-line')).toHaveCount(0);
    await expect(page.getByTestId('measure-hint-text')).toContainText(
      '依次拾取角顶点与两条边方向点，测量夹角',
    );
    await clickWorld(140, 10);
    await clickWorld(200, 10);
    await clickWorld(140, 60);
    await expect(page.locator('[data-measure-kind="angle"]')).toHaveCount(1);
    await expect(
      page.locator('[data-measure-kind="angle"]').first().getByTestId('measure-callout-index'),
    ).toHaveText('M4');
    await expect(
      page.locator('[data-measure-kind="angle"]').first().getByTestId('measure-callout-primary'),
    ).toHaveText('90.00°');
    await expect(page.locator('[data-measure-kind="angle"]').first()).toContainText('补角 90.00°');
    await expect(page.getByTestId('measure-selection-capsule')).toHaveCount(0);

    // M-06: Arc tool -> no bottom arc bar; step prompts live in MeasureToolSubPanel and live/committed metrics in on-canvas callout box
    await page.getByTestId('measure-mode-arc').click();
    await expect(page.getByTestId('measure-arc-bottom-bar')).toHaveCount(0);
    await expect(page.getByTestId('measure-hint-text')).toContainText('单击圆弧图元');

    // Analytic 1-click ARC0 arc length (center 180,115, R=30, 90 deg -> 47.12 mm)
    await clickWorld(180 + 30 * Math.SQRT1_2, 115 + 30 * Math.SQRT1_2);
    await expect(page.locator('[data-measure-kind="arc"]')).toHaveCount(1);
    await expect(page.locator('[data-measure-kind="arc"]').first()).toContainText('47.12 mm');
    await expect(page.locator('[data-measure-kind="arc"]').first()).toContainText(
      '半径 30.00 mm · 弦长 42.43 mm · 角度 90.00°',
    );

    // 3-point directed major arc (> 180°): center (140, 130), R=20, P_start=(160,130), P_end=(140,150), P_on=(120,130) -> ~270°
    await clickWorld(160, 130);
    await expect(page.getByTestId('measure-hint-text')).toContainText('指定圆弧端点');
    await clickWorld(140, 150);
    await expect(page.getByTestId('measure-hint-text')).toContainText('指定圆弧上一点');
    const pOnScreen = toScreen(120, 130);
    await page.mouse.move(pOnScreen.sx, pOnScreen.sy);
    await expect(page.getByTestId('measure-draft-readout')).toBeVisible();
    const liveSecondaryText = (await page.getByTestId('measure-draft-secondary').textContent()) ?? '';
    expect(liveSecondaryText).toContain('半径');
    expect(liveSecondaryText).toContain('弦长');
    expect(liveSecondaryText).toContain('角度');
    const liveAngleMatch = liveSecondaryText.match(/角度\s*(\d+(?:\.\d+)?)°/);
    expect(liveAngleMatch).not.toBeNull();
    expect(Number(liveAngleMatch![1])).toBeGreaterThan(265);
    expect(Number(liveAngleMatch![1])).toBeLessThan(275);
    await page.mouse.click(pOnScreen.sx, pOnScreen.sy);
    await expect(page.locator('[data-measure-kind="arc"]')).toHaveCount(2);
    const committedArcText = (await page.locator('[data-measure-kind="arc"]').nth(1).textContent()) ?? '';
    expect(committedArcText).toContain('半径');
    expect(committedArcText).toContain('弦长');
    const angleMatch = committedArcText.match(/角度\s*(\d+(?:\.\d+)?)°/);
    expect(angleMatch).not.toBeNull();
    expect(Number(angleMatch![1])).toBeGreaterThan(265);
    expect(Number(angleMatch![1])).toBeLessThan(275);

    // M-05 exact endpoint coordinate callout at (120, 60) with unified 图三 format (X ... mm · Y ... mm)
    await page.getByTestId('measure-mode-coordinate').click();
    await clickWorld(120, 60);
    await expect(page.locator('[data-measure-kind="coordinate"]')).toHaveCount(1);
    await expect(
      page.locator('[data-measure-kind="coordinate"]').first().getByTestId('measure-callout-index'),
    ).toHaveText('M7');
    await expect(page.locator('[data-measure-kind="coordinate"]').first()).toContainText(
      'X 120.00 mm · Y 60.00 mm',
    );

    // Open right-hand Measurement Ledger panel via sub-panel switch and verify 2-column settings strip, per-row 空间 · 比例, and 1-metric-per-line layout
    await page.getByTestId('toggle-measure-ledger').check();
    const ledgerPanel = page.getByTestId('measure-ledger-panel');
    await expect(ledgerPanel).toBeVisible();
    await expect(page.getByTestId('measure-ledger-count')).toHaveText('7');
    await expect(page.getByTestId('btn-measure-export-csv')).toHaveCount(0);
    await expect(page.getByTestId('btn-measure-calibration')).toHaveCount(0);
    await expect(page.getByTestId('measure-unit-equivalents')).toHaveCount(0);
    await expect(page.getByTestId('measure-ledger-settings-strip')).toBeVisible();

    const rowSpaceScaleBadges = ledgerPanel.getByTestId('measure-ledger-row-space-scale');
    await expect(rowSpaceScaleBadges).toHaveCount(7);
    await expect(rowSpaceScaleBadges.first()).toHaveText('模型空间 · 1:1');
    await expect(rowSpaceScaleBadges.nth(6)).toHaveText('模型空间 · 1:1');

    // Verify 1-metric-per-line breakdown (M1 length: 1 primary + 3 secondary lines; M7 coordinate: 2 primary lines, 0 secondary lines)
    const ledgerRows = ledgerPanel.locator('ul li');
    await expect(ledgerRows.first().getByTestId('measure-ledger-primary-line')).toHaveText([
      '120.00 mm',
    ]);
    await expect(ledgerRows.first().getByTestId('measure-ledger-secondary-line')).toHaveText([
      'ΔX 120.00 mm',
      'ΔY 0.00 mm',
      '角度 0.00°',
    ]);
    await expect(ledgerRows.nth(6).getByTestId('measure-ledger-primary-line')).toHaveText([
      'X 120.00 mm',
      'Y 60.00 mm',
    ]);
    await expect(ledgerRows.nth(6).getByTestId('measure-ledger-secondary-line')).toHaveCount(0);

    // Decoupled 设置比例 disclosure toggle: keeps active tool highlight & hint, text/decimal input commits only on Enter/blur, scales same-space callouts & ledger rows while leaving angle invariant
    const scaleToggle = page.getByTestId('measure-mode-scale');
    await expect(scaleToggle).toHaveAttribute('aria-expanded', 'false');
    await expect(scaleToggle).not.toHaveAttribute('role', 'radio');
    await expect(scaleToggle).toContainText('设置比例');
    await scaleToggle.click();
    await expect(scaleToggle).toHaveAttribute('aria-expanded', 'true');
    await expect(page.getByTestId('measure-scale-drawer')).toBeVisible();
    await expect(page.getByTestId('measure-mode-coordinate')).toHaveAttribute('aria-checked', 'true');
    await expect(page.getByTestId('measure-hint-text')).toContainText('世界坐标系');

    const scaleInput = page.getByTestId('measure-scale-input');
    await expect(scaleInput).toHaveAttribute('type', 'text');
    await expect(scaleInput).toHaveAttribute('inputmode', 'decimal');
    // Typing without Enter/blur must NOT prematurely mutate readouts
    await scaleInput.fill('150');
    await expect(lengthCallout).toContainText('120.00 mm');
    await expect(rowSpaceScaleBadges.first()).toHaveText('模型空间 · 1:1');
    // Commit via Enter -> same-space length scales 150x, ledger updates to 模型空间 · 1:150, angle stays 90.00°!
    await scaleInput.press('Enter');
    await expect(lengthCallout).toContainText('18000.00 mm');
    await expect(
      page.locator('[data-measure-kind="angle"]').first().getByTestId('measure-callout-primary'),
    ).toHaveText('90.00°');
    await expect(rowSpaceScaleBadges.first()).toHaveText('模型空间 · 1:150');
    await expect(rowSpaceScaleBadges.nth(6)).toHaveText('模型空间 · 1:150');
    // Reset button restores 1:1 cleanly
    const resetScaleBtn = page.getByTestId('btn-measure-scale-reset');
    await expect(resetScaleBtn).toBeVisible();
    await resetScaleBtn.click();
    await expect(lengthCallout).toContainText('120.00 mm');
    await expect(rowSpaceScaleBadges.first()).toHaveText('模型空间 · 1:1');
    await expect(resetScaleBtn).toHaveCount(0);
    await scaleToggle.click();
    await expect(scaleToggle).toHaveAttribute('aria-expanded', 'false');

    // Drag first callout pill by (+40, -25) px and confirm offset updates without occluding
    const firstCallout = page.locator('[data-measure-kind="length"]').first();
    const beforeBox = (await firstCallout.boundingBox())!;
    await page.mouse.move(beforeBox.x + beforeBox.width / 2, beforeBox.y + beforeBox.height / 2);
    await page.mouse.down();
    await page.mouse.move(
      beforeBox.x + beforeBox.width / 2 + 40,
      beforeBox.y + beforeBox.height / 2 - 25,
      { steps: 5 },
    );
    await page.mouse.up();
    const afterOffsetX = Number(await firstCallout.getAttribute('data-offset-x'));
    const afterOffsetY = Number(await firstCallout.getAttribute('data-offset-y'));
    expect(Math.abs(afterOffsetX - 40)).toBeLessThanOrEqual(4);
    expect(Math.abs(afterOffsetY + 25)).toBeLessThanOrEqual(4);

    // Capture live screenshot artifact when requested by verification harness
    const screenshotPath = process.env.XCAD_M3C_SCREENSHOT_PATH;
    if (screenshotPath) {
      await page.screenshot({ path: screenshotPath, fullPage: true });
    }

    // M-08: Live lossless unit switching mm -> m -> ft -> mm via themed Popover Listbox
    await page.getByTestId('measure-unit-select').click();
    await expect(page.getByTestId('measure-unit-listbox')).toBeVisible();
    await page.getByTestId('measure-unit-option-m').click();
    await expect(firstCallout).toContainText('0.12 m');

    await page.getByTestId('measure-unit-select').click();
    await page.getByTestId('measure-unit-option-ft').click();
    await expect(firstCallout).toContainText('0.39 ft');

    // Escape closes ONLY the open unit listbox without closing MeasureLedgerPanel
    await page.getByTestId('measure-unit-select').click();
    await expect(page.getByTestId('measure-unit-listbox')).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('measure-unit-listbox')).toHaveCount(0);
    await expect(page.getByTestId('measure-ledger-panel')).toBeVisible();

    await page.getByTestId('measure-unit-select').click();
    await page.getByTestId('measure-unit-option-mm').click();
    await expect(firstCallout).toContainText('120.00 mm');

    // Close right ledger so canvas-only direct deletion is verified without opening ledger
    await page.getByTestId('measure-ledger-close').click();
    await expect(page.getByTestId('measure-ledger-panel')).toHaveCount(0);

    // Click committed length callout card in Measure mode -> floating M1 | 长度 | 复制 | 删除 capsule opens
    await firstCallout.click();
    await expect(page.getByTestId('measure-selection-capsule')).toBeVisible();
    await expect(page.getByTestId('measure-capsule-index')).toHaveText('M1');
    await expect(page.getByTestId('measure-capsule-label')).toHaveText('长度');
    const capsuleCopyBtn = page.getByTestId('btn-measure-capsule-copy');
    await expect(capsuleCopyBtn).toBeVisible();
    await page.context().grantPermissions(['clipboard-read', 'clipboard-write']);
    await capsuleCopyBtn.click();
    await expect(capsuleCopyBtn).toContainText('已复制');
    await expect
      .poll(() => page.evaluate(() => navigator.clipboard.readText()))
      .toBe('M1 长度 120.00 mm（ΔX 120.00 mm · ΔY 0.00 mm · 角度 0.00°）');
    await page.getByTestId('btn-measure-capsule-delete').click();
    await expect(page.getByTestId('measure-selection-capsule')).toHaveCount(0);
    await expect(page.locator('[data-measure-kind="length"]')).toHaveCount(0);
    await expect(page.getByTestId('measure-subpanel-ledger-count')).toHaveText('6');

    // Single Escape in Measure mode (no draft) exits back to Pan mode
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('measure-tool-subpanel')).toHaveCount(0);
    await expect(page.getByTestId('tool-pan')).toHaveAttribute('aria-pressed', 'true');

    // In Pan mode, click committed angle callout card -> capsule opens -> Delete key removes record
    const angleCallout = page.locator('[data-measure-kind="angle"]').first();
    await angleCallout.click();
    await expect(page.getByTestId('measure-selection-capsule')).toBeVisible();
    await expect(page.getByTestId('measure-capsule-label')).toHaveText('角度');
    await page.keyboard.press('Delete');
    await expect(page.getByTestId('measure-selection-capsule')).toHaveCount(0);
    await expect(page.locator('[data-measure-kind="angle"]')).toHaveCount(0);

    // In Pan mode, click committed coordinate callout card -> Escape clears selection capsule without deleting
    const coordCallout = page.locator('[data-measure-kind="coordinate"]').first();
    await coordCallout.click();
    await expect(page.getByTestId('measure-selection-capsule')).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('measure-selection-capsule')).toHaveCount(0);
    await expect(page.locator('[data-measure-kind="coordinate"]')).toHaveCount(1);

    // ClearMeasurementsConfirmDialog guards btn-measure-clear-all: Cancel preserves records, Confirm clears all
    await page.keyboard.press('m');
    await expect(page.getByTestId('measure-tool-subpanel')).toBeVisible();
    await page.getByTestId('toggle-measure-ledger').check();
    await expect(page.getByTestId('measure-ledger-panel')).toBeVisible();
    await expect(page.getByTestId('measure-ledger-count')).toHaveText('5');
    await page.getByTestId('btn-measure-clear-all').click();
    await expect(page.getByTestId('clear-measurements-dialog')).toBeVisible();
    await page.getByTestId('btn-cancel-clear-measurements').click();
    await expect(page.getByTestId('clear-measurements-dialog')).not.toBeVisible();
    await expect(page.getByTestId('measure-ledger-count')).toHaveText('5');
    await page.getByTestId('btn-measure-clear-all').click();
    await expect(page.getByTestId('clear-measurements-dialog')).toBeVisible();
    await page.getByTestId('btn-confirm-clear-measurements').click();
    await expect(page.getByTestId('clear-measurements-dialog')).not.toBeVisible();
    await expect(page.getByTestId('measure-ledger-count')).toHaveText('0');
    await expect(page.locator('[data-measure-kind="coordinate"]')).toHaveCount(0);

    expect(pageErrors).toEqual([]);
  });

  test('2. Verifies 1:100 Paper Space VPT0 true-scale measurement and space-isolated 2-point calibration (M-07)', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    await page.goto('/');
    await uploadBuffer(page, 'm3c_paper_vp_1_100.dxf', buildM3cPaperViewportDxf());
    await expect(page.getByTestId('loading-indicator')).toHaveCount(0);
    await expect(page.getByTestId('btn-layout-switcher')).toBeVisible();

    // Switch to Paper Space layout via LayoutPanel
    await page.getByTestId('btn-layout-switcher').click();
    await expect(page.getByTestId('layout-panel')).toBeVisible();
    const layoutOptions = page.locator('[data-testid="layout-panel"] [role="option"]');
    const paperOpt = layoutOptions.filter({ hasNotText: /^Model$/i }).first();
    const paperName = ((await paperOpt.textContent()) ?? '').trim();
    await paperOpt.click();
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('loading-indicator')).toHaveCount(0);

    const toScreen = await calibrateWorldToScreen(page);

    await page.keyboard.press('m');
    await expect(page.getByTestId('measure-tool-subpanel')).toBeVisible();

    const clickWorld = async (wx: number, wy: number) => {
      const { sx, sy } = toScreen(wx, wy);
      await page.mouse.move(sx, sy);
      await page.mouse.click(sx, sy);
    };

    // 1. Measure 50 mm projected beam inside 1:100 viewport (95,90)-(145,90) -> must read true model scale 5000.00 mm!
    await clickWorld(95, 90);
    await clickWorld(145, 90);
    const vpCallout = page.locator('[data-measure-kind="length"]').first();
    await expect(vpCallout).toContainText('5000.00 mm');

    // 2. Measure 100 mm titleblock scale bar on PaperSheet 1:1 (20,20)-(120,20) -> must read 100.00 mm!
    await clickWorld(20, 20);
    await clickWorld(120, 20);
    const paperCallout = page.locator('[data-measure-kind="length"]').nth(1);
    await expect(paperCallout).toContainText('100.00 mm');

    // 3. Space-isolated 2-point reference calibration on PaperSheet (even while VP #1 item is selected!) -> non-blocking TwoPointScalePopover (100 mm raw -> 200 mm real = 2.0x)
    await vpCallout.click();
    await page.getByTestId('measure-mode-scale').click();
    await expect(page.getByTestId('measure-scale-drawer')).toBeVisible();
    await page.getByTestId('btn-measure-two-point-cal').click();

    // Pick 2 reference points along PaperSheet bar (20,20) -> (120,20)
    await clickWorld(20, 20);
    await clickWorld(120, 20);

    const popover = page.getByTestId('two-point-scale-popover');
    await expect(popover).toBeVisible();
    await expect(popover).toContainText('输入两点实际长度');
    await expect(popover).toContainText('当前图面距离 100.00 mm');

    await page.getByTestId('two-point-scale-input').fill('200');
    await page.getByTestId('two-point-scale-unit').selectOption('mm');
    await page.getByTestId('btn-two-point-scale-confirm').click();
    await expect(popover).toHaveCount(0);

    // PaperSheet callout immediately updates to 200.00 mm while VP #1 (1:100) stays strictly isolated at 5000.00 mm!
    await expect(paperCallout).toContainText('200.00 mm');
    await expect(vpCallout).toContainText('5000.00 mm');

    // 3b. Inline 1 : N text/decimal input keeps the picked PaperSheet space as target, does NOT prematurely mutate on typing, and commits on Enter (isolating VP #1)
    await expect(page.getByTestId('measure-scale-space-badge')).toContainText('图纸空间');
    const paperScaleInput = page.getByTestId('measure-scale-input');
    await expect(paperScaleInput).toHaveAttribute('type', 'text');
    await expect(paperScaleInput).toHaveAttribute('inputmode', 'decimal');
    await paperScaleInput.fill('3');
    await expect(paperCallout).toContainText('200.00 mm');
    await paperScaleInput.press('Enter');
    await expect(paperCallout).toContainText('300.00 mm');
    await expect(vpCallout).toContainText('5000.00 mm');

    // 4. Precision 0..6 live update & per-row mixed-space badges (视口 #1 · 1:100 vs 图纸空间 · 1:3) in 2-column MeasureLedgerPanel
    await page.getByTestId('toggle-measure-ledger').check();
    const paperLedgerPanel = page.getByTestId('measure-ledger-panel');
    await expect(paperLedgerPanel).toBeVisible();
    await expect(paperLedgerPanel.getByTestId('measure-ledger-row-space-scale')).toHaveText([
      '视口 #1 · 1:100',
      '图纸空间 · 1:3',
    ]);
    await page.getByTestId('measure-precision-select').click();
    await expect(page.getByTestId('measure-precision-listbox')).toBeVisible();
    await page.getByTestId('measure-precision-option-4').click();
    await expect(vpCallout).toContainText('5000.0000 mm');

    // 5. Switch to Model layout, mutate Model scale to 1:150, then return to Paper layout -> strict cross-layout scale & ledger isolation!
    await page.getByTestId('btn-layout-switcher').click();
    await expect(page.getByTestId('layout-panel')).toBeVisible();
    await page.getByTestId('layout-option-Model').click();
    await expect(page.getByTestId('loading-indicator')).toHaveCount(0);
    await expect(page.locator('[data-measure-kind="length"]')).toHaveCount(0);

    // Record a coordinate in Model space and calibrate Model to 1:150
    await page.keyboard.press('Escape');
    await page.getByTestId('measure-mode-coordinate').click();
    const modelCanvasBox = (await page.getByTestId('cad-canvas').boundingBox())!;
    await page.mouse.click(
      modelCanvasBox.x + modelCanvasBox.width * 0.5,
      modelCanvasBox.y + modelCanvasBox.height * 0.5,
    );
    await expect(page.locator('[data-measure-kind="coordinate"]')).toHaveCount(1);
    const modelScaleToggle = page.getByTestId('measure-mode-scale');
    if ((await modelScaleToggle.getAttribute('aria-expanded')) !== 'true') {
      await modelScaleToggle.click();
    }
    const modelScaleInput = page.getByTestId('measure-scale-input');
    await modelScaleInput.fill('150');
    await modelScaleInput.press('Enter');
    await expect(page.getByTestId('measure-ledger-row-space-scale').first()).toHaveText(
      '模型空间 · 1:150',
    );

    // Return to Paper layout -> Paper VP #1 (5000.0000 mm, 视口 #1 · 1:100) and PaperSheet (300.0000 mm, 图纸空间 · 1:3) stay untouched!
    await page.getByTestId('btn-layout-switcher').click();
    await expect(page.getByTestId('layout-panel')).toBeVisible();
    await page.getByTestId(`layout-option-${paperName}`).click();
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('loading-indicator')).toHaveCount(0);
    await expect(page.locator('[data-measure-kind="length"]')).toHaveCount(2);
    await expect(vpCallout).toContainText('5000.0000 mm');
    await expect(paperCallout).toContainText('300.0000 mm');
    await expect(page.getByTestId('measure-ledger-row-space-scale')).toHaveText([
      '视口 #1 · 1:100',
      '图纸空间 · 1:3',
    ]);

    expect(pageErrors).toEqual([]);
  });

  test('3. Verifies zero HUD collisions across desktop search & narrow viewports (640×900, 600×800, 390×844) incl. populated ledger vs Arc bar', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    await page.goto('/');
    await uploadBuffer(page, 'm3c_narrow_hud.dxf', buildM3cModelDxf());
    await expect(page.getByTestId('loading-indicator')).toHaveCount(0);
    await expect(page.getByTestId('btn-layout-switcher')).toBeVisible();

    // P1-e: At 1440×900, Ctrl+F exits Measure cleanly under left-rail single-focus and Escape returns to 平移
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.keyboard.press('m');
    await expect(page.getByTestId('measure-tool-subpanel')).toBeVisible();
    await page.keyboard.press('Control+f');
    await expect(page.getByTestId('text-search-panel')).toBeVisible();
    await expect(page.getByTestId('measure-tool-subpanel')).toHaveCount(0);
    await expect(page.getByTestId('tool-search')).toHaveAttribute('aria-pressed', 'true');
    await expect(page.getByTestId('tool-pan')).toHaveAttribute('aria-pressed', 'false');
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('text-search-panel')).toHaveCount(0);
    await expect(page.getByTestId('measure-tool-subpanel')).toHaveCount(0);
    await expect(page.getByTestId('tool-pan')).toHaveAttribute('aria-pressed', 'true');

    // Re-enter Measure mode & populate 8 coordinate measurements so MeasureLedgerPanel overflows & scrolls on narrow viewports (P1-f)
    await page.keyboard.press('m');
    await expect(page.getByTestId('measure-tool-subpanel')).toBeVisible();
    await page.getByTestId('measure-mode-coordinate').click();
    const canvas = page.getByTestId('cad-canvas');
    const cbox = (await canvas.boundingBox())!;
    for (let i = 0; i < 8; i += 1) {
      const col = i % 4;
      const row = Math.floor(i / 4);
      await page.mouse.click(
        cbox.x + cbox.width * (0.34 + col * 0.16),
        cbox.y + cbox.height * (0.28 + row * 0.34),
      );
    }
    await expect(page.getByTestId('measure-subpanel-ledger-count')).toHaveText('8');
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('measure-tool-subpanel')).toHaveCount(0);

    for (const vp of [
      { width: 640, height: 900 },
      { width: 600, height: 800 },
      { width: 390, height: 844 },
    ]) {
      await page.setViewportSize(vp);
      await page.keyboard.press('m');
      await expect(page.getByTestId('measure-tool-subpanel')).toBeVisible();

      // Switch to 测量弧长 -> no bottom arc bar is mounted, telemetry & snap capsule stay unobstructed
      await page.getByTestId('measure-mode-arc').click();
      await expect(page.getByTestId('measure-arc-bottom-bar')).toHaveCount(0);
      const statusBox = (await page.getByTestId('status-capsule').boundingBox())!;

      // Toggle populated 测量台账 (8 records) ON -> sub-panel displaces and ledger clears bottom telemetry capsule!
      await page.getByTestId('toggle-measure-ledger').click();
      const ledgerPanel = page.getByTestId('measure-ledger-panel');
      await expect(ledgerPanel).toBeVisible();
      await expect(page.getByTestId('measure-tool-subpanel')).toHaveCount(0);
      const ledgerBox = (await ledgerPanel.boundingBox())!;
      expect(ledgerBox.y + ledgerBox.height).toBeLessThanOrEqual(statusBox.y + 1);

      // Closing ledger restores sub-panel
      await page.getByTestId('measure-ledger-close').click();
      await expect(ledgerPanel).toHaveCount(0);
      await expect(page.getByTestId('measure-tool-subpanel')).toBeVisible();

      // P1-h: Opening Layer panel (L) at narrow viewport displaces sub-panel; Escape restores sub-panel
      await page.keyboard.press('l');
      await expect(page.getByTestId('layer-panel')).toBeVisible();
      await expect(page.getByTestId('measure-tool-subpanel')).toHaveCount(0);
      await page.keyboard.press('Escape');
      await expect(page.getByTestId('layer-panel')).toHaveCount(0);
      await expect(page.getByTestId('measure-tool-subpanel')).toBeVisible();

      await page.keyboard.press('Escape');
      await expect(page.getByTestId('measure-tool-subpanel')).toHaveCount(0);
    }

    // Issue 3: Clicking or keyboard-focusing tool-measure then pressing Escape returns to 平移
    // with ZERO lingering :focus-visible white outline ring on the left rail button.
    await page.setViewportSize({ width: 1280, height: 800 });
    const measureBtn = page.getByTestId('tool-measure');
    await measureBtn.click();
    await expect(page.getByTestId('measure-tool-subpanel')).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('measure-tool-subpanel')).toHaveCount(0);
    await expect(page.getByTestId('tool-pan')).toHaveAttribute('aria-pressed', 'true');
    const afterPointerEsc = await measureBtn.evaluate((el) => ({
      isActiveElement: document.activeElement === el,
      outlineStyle: window.getComputedStyle(el).outlineStyle,
    }));
    expect(afterPointerEsc.isActiveElement).toBe(false);
    expect(afterPointerEsc.outlineStyle).toBe('none');

    // Also verify keyboard-focused entry -> Escape clears focus cleanly
    await measureBtn.focus();
    await page.keyboard.press('Enter');
    await expect(page.getByTestId('measure-tool-subpanel')).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('measure-tool-subpanel')).toHaveCount(0);
    await expect(page.getByTestId('tool-pan')).toHaveAttribute('aria-pressed', 'true');
    const afterKeyboardEsc = await measureBtn.evaluate((el) => ({
      isActiveElement: document.activeElement === el,
      outlineStyle: window.getComputedStyle(el).outlineStyle,
    }));
    expect(afterKeyboardEsc.isActiveElement).toBe(false);
    expect(afterKeyboardEsc.outlineStyle).toBe('none');

    expect(pageErrors).toEqual([]);
  });
});
