import fs from 'node:fs/promises';
import { expect, test, type Page } from '@playwright/test';

interface Point2D {
  x: number;
  y: number;
}

type TransformFn = (x: number, y: number) => Point2D;

const IDENTITY_TRANSFORM: TransformFn = (x, y) => ({ x, y });

function makeSimilarityTransform(
  scale: number,
  angleDeg: number,
  tx: number,
  ty: number,
): TransformFn {
  const rad = (angleDeg * Math.PI) / 180;
  const c = Math.cos(rad);
  const s = Math.sin(rad);
  return (x: number, y: number) => ({
    x: tx + scale * (x * c - y * s),
    y: ty + scale * (x * s + y * c),
  });
}

function fmt(v: number): string {
  return v.toFixed(4);
}

function pushPolylineRect(
  lines: string[],
  layer: string,
  aci: number,
  x0: number,
  y0: number,
  x1: number,
  y1: number,
  tf: TransformFn,
): void {
  const pts = [tf(x0, y0), tf(x1, y0), tf(x1, y1), tf(x0, y1)];
  lines.push('0', 'LWPOLYLINE', '8', layer, '62', String(aci), '90', '4', '70', '1');
  for (const p of pts) {
    lines.push('10', fmt(p.x), '20', fmt(p.y));
  }
}

function pushSolidHatchRect(
  lines: string[],
  layer: string,
  aci: number,
  x0: number,
  y0: number,
  x1: number,
  y1: number,
  tf: TransformFn,
): void {
  const pts = [tf(x0, y0), tf(x1, y0), tf(x1, y1), tf(x0, y1)];
  lines.push(
    '0', 'HATCH',
    '8', layer,
    '62', String(aci),
    '2', 'SOLID',
    '70', '1',
    '71', '0',
    '91', '1',
    '92', '2',
    '72', '0',
    '73', '1',
    '93', '4',
  );
  for (const p of pts) {
    lines.push('10', fmt(p.x), '20', fmt(p.y));
  }
  lines.push('97', '0', '75', '0', '76', '1', '98', '0');
}

function pushLine(
  lines: string[],
  layer: string,
  aci: number,
  x0: number,
  y0: number,
  x1: number,
  y1: number,
  tf: TransformFn,
): void {
  const a = tf(x0, y0);
  const b = tf(x1, y1);
  lines.push(
    '0', 'LINE',
    '8', layer,
    '62', String(aci),
    '10', fmt(a.x), '20', fmt(a.y), '30', '0.0',
    '11', fmt(b.x), '21', fmt(b.y), '31', '0.0',
  );
}

function pushWipeoutRect(
  lines: string[],
  layer: string,
  x0: number,
  y0: number,
  x1: number,
  y1: number,
  tf: TransformFn,
): void {
  const p0 = tf(x0, y0);
  const pu = tf(x1, y0);
  const pv = tf(x0, y1);
  lines.push(
    '0', 'WIPEOUT',
    '8', layer,
    '10', fmt(p0.x), '20', fmt(p0.y), '30', '0.0',
    '11', fmt(pu.x - p0.x), '21', fmt(pu.y - p0.y), '31', '0.0',
    '12', fmt(pv.x - p0.x), '22', fmt(pv.y - p0.y), '32', '0.0',
    '13', '1.0', '23', '1.0',
    '70', '7',
    '71', '1',
    '91', '2',
    '14', '-0.5', '24', '-0.5',
    '14', '0.5', '24', '0.5',
  );
}

function pushText(
  lines: string[],
  layer: string,
  aci: number,
  x: number,
  y: number,
  height: number,
  text: string,
  tf: TransformFn,
): void {
  const p = tf(x, y);
  lines.push(
    '0', 'TEXT',
    '8', layer,
    '62', String(aci),
    '10', fmt(p.x), '20', fmt(p.y), '30', '0.0',
    '40', fmt(height),
    '1', text,
  );
}

/**
 * Builds v1 or v2 architectural plan DXF (`$INSUNITS = 4`, mm):
 * - Shared solid floor `HATCH` `(10,10)-(190,110)` (ACI 8)
 * - Shared outer structural frame `(0,0)-(200,120)` + center column `(100,0)-(100,120)`
 * - Shared `WIPEOUT` mask `(130,20)-(175,55)` (must NOT produce false diff blocks!)
 * - v1 only (REMOVED): solid partition strip `(25,28)-(80,36)` + wall `(25,46)-(80,46)` + `"OLD"` atop hatch
 * - v2 only (ADDED): solid partition strip `(25,74)-(80,82)` + wall `(25,94)-(80,94)` + `"NEW"` atop hatch
 */
function buildCompareVersionDxf(
  version: 'v1' | 'v2',
  tf: TransformFn = IDENTITY_TRANSFORM,
): Buffer {
  const lines: string[] = [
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
    '0', 'LAYER', '2', 'SLAB', '70', '0', '62', '8', '6', 'CONTINUOUS',
    '0', 'LAYER', '2', 'WALLS', '70', '0', '62', '7', '6', 'CONTINUOUS',
    '0', 'LAYER', '2', 'REVISION', '70', '0', '62', '3', '6', 'CONTINUOUS',
    '0', 'ENDTAB',
    '0', 'ENDSEC',
    '0', 'SECTION',
    '2', 'ENTITIES',
  ];

  // Shared solid hatch slab (tests occlusion-safe diffing for geometry painted ON TOP of a solid hatch)
  pushSolidHatchRect(lines, 'SLAB', 8, 10, 10, 190, 110, tf);

  // Shared structural walls & perimeter (thick solid bands + crisp lines for deterministic pixel hits)
  pushPolylineRect(lines, 'WALLS', 7, 0, 0, 200, 120, tf);
  pushSolidHatchRect(lines, 'WALLS', 7, 0, 116, 200, 120, tf);
  pushLine(lines, 'WALLS', 7, 100, 0, 100, 120, tf);

  // Shared WIPEOUT mask atop the floor slab (must stay neutral background, zero false diff!)
  pushWipeoutRect(lines, 'SLAB', 130, 20, 175, 55, tf);

  if (version === 'v1') {
    // Removed elements (v1 only): stroke + text ATOP solid floor hatch, plus solid hatch bay outside slab
    pushLine(lines, 'REVISION', 1, 25, 48, 80, 48, tf);
    pushLine(lines, 'REVISION', 1, 25, 47, 80, 47, tf);
    pushText(lines, 'REVISION', 1, 120, 70, 8, 'OLD', tf);
    pushSolidHatchRect(lines, 'REVISION', 1, 10, 124, 65, 134, tf);
  } else {
    // Added elements (v2 only): stroke + text ATOP solid floor hatch, plus solid hatch bay outside slab
    pushLine(lines, 'REVISION', 3, 25, 94, 80, 94, tf);
    pushLine(lines, 'REVISION', 3, 25, 93, 80, 93, tf);
    pushText(lines, 'REVISION', 3, 120, 88, 8, 'NEW', tf);
    pushSolidHatchRect(lines, 'REVISION', 3, 135, 124, 190, 134, tf);
  }

  lines.push('0', 'ENDSEC', '0', 'EOF');
  return Buffer.from(lines.join('\r\n') + '\r\n', 'utf8');
}

/** Builds a 3rd/4th discipline overlay DXF (HVAC or Electrical) aligned to `(0,0)-(200,120)`. */
function buildDisciplineOverlayDxf(kind: 'hvac' | 'elec'): Buffer {
  const lines: string[] = [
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
    '0', 'LAYER', '2', kind.toUpperCase(), '70', '0', '62', kind === 'hvac' ? '5' : '6', '6', 'CONTINUOUS',
    '0', 'ENDTAB',
    '0', 'ENDSEC',
    '0', 'SECTION',
    '2', 'ENTITIES',
  ];

  // Outer anchor frame
  pushPolylineRect(lines, '0', 7, 0, 0, 200, 120, IDENTITY_TRANSFORM);
  if (kind === 'hvac') {
    // Horizontal HVAC duct band in upper-right quadrant (115, 76)-(185, 86)
    pushSolidHatchRect(lines, 'HVAC', 5, 115, 76, 185, 86, IDENTITY_TRANSFORM);
  } else {
    // Vertical Electrical riser band in lower-right quadrant (155, 16)-(167, 66)
    pushSolidHatchRect(lines, 'ELEC', 6, 155, 16, 167, 66, IDENTITY_TRANSFORM);
  }

  lines.push('0', 'ENDSEC', '0', 'EOF');
  return Buffer.from(lines.join('\r\n') + '\r\n', 'utf8');
}

async function uploadBuffer(page: Page, name: string, buf: Buffer): Promise<void> {
  await page.getByTestId('file-input').setInputFiles({
    name,
    mimeType: 'application/dxf',
    buffer: buf,
  });
}

function parseCoordReadout(text: string): Point2D {
  const match = text.match(/X\s*(-?\d+(?:\.\d+)?)\s*·\s*Y\s*(-?\d+(?:\.\d+)?)/);
  if (!match) {
    throw new Error(`Could not parse coordinate readout: "${text}"`);
  }
  return { x: Number.parseFloat(match[1]!), y: Number.parseFloat(match[2]!) };
}

async function calibrateWorldToScreen(
  page: Page,
): Promise<(wx: number, wy: number) => { sx: number; sy: number }> {
  const snapBtn = page.getByTestId('btn-osnap-toggle');
  const wasSnapEnabled = (await snapBtn.getAttribute('aria-pressed')) === 'true';
  if (wasSnapEnabled) {
    await snapBtn.click();
    await expect(snapBtn).toHaveAttribute('aria-pressed', 'false');
  }

  const box = (await page.getByTestId('cad-canvas').boundingBox())!;
  const p1 = { sx: box.x + 170, sy: box.y + box.height - 160 };
  const p2 = { sx: box.x + 330, sy: box.y + box.height - 260 };

  await page.mouse.move(p1.sx, p1.sy);
  await expect(page.getByTestId('coord-readout')).not.toHaveText(/X --/);
  const w1 = parseCoordReadout((await page.getByTestId('coord-readout').textContent()) ?? '');

  await page.mouse.move(p2.sx, p2.sy);
  const w2 = parseCoordReadout((await page.getByTestId('coord-readout').textContent()) ?? '');

  if (wasSnapEnabled) {
    await snapBtn.click();
    await expect(snapBtn).toHaveAttribute('aria-pressed', 'true');
  }

  const scaleX = (p2.sx - p1.sx) / (w2.x - w1.x);
  const scaleY = (p2.sy - p1.sy) / (w2.y - w1.y);
  return (wx: number, wy: number) => ({
    sx: p1.sx + (wx - w1.x) * scaleX,
    sy: p1.sy + (wy - w1.y) * scaleY,
  });
}

interface SampledPixel {
  r: number;
  g: number;
  b: number;
  a: number;
}

/**
 * Samples a small `(2*radius+1)^2` pixel neighborhood from the live WebGL2 `<canvas>`
 * (`preserveDrawingBuffer: true`) at CSS coordinates `(sx, sy)` and returns all pixels.
 */
async function sampleCanvasRegion(
  page: Page,
  sx: number,
  sy: number,
  radius = 3,
): Promise<SampledPixel[]> {
  return page.evaluate(
    ({ clientX, clientY, r }) => {
      const canvas = document.querySelector<HTMLCanvasElement>('[data-testid="cad-canvas"]');
      if (!canvas) throw new Error('cad-canvas missing');
      const rect = canvas.getBoundingClientRect();
      const dprX = canvas.width / Math.max(1, rect.width);
      const dprY = canvas.height / Math.max(1, rect.height);
      const cx = Math.round((clientX - rect.left) * dprX);
      const cy = Math.round((clientY - rect.top) * dprY);

      const scratch = document.createElement('canvas');
      const size = r * 2 + 1;
      scratch.width = size;
      scratch.height = size;
      const ctx = scratch.getContext('2d', { willReadFrequently: true });
      if (!ctx) throw new Error('2d context unavailable');
      ctx.drawImage(canvas, cx - r, cy - r, size, size, 0, 0, size, size);
      const data = ctx.getImageData(0, 0, size, size).data;
      const out: Array<{ r: number; g: number; b: number; a: number }> = [];
      for (let i = 0; i < data.length; i += 4) {
        out.push({ r: data[i]!, g: data[i + 1]!, b: data[i + 2]!, a: data[i + 3]! });
      }
      return out;
    },
    { clientX: sx, clientY: sy, r: radius },
  );
}

function hasGreenDiffPixel(pixels: readonly SampledPixel[]): boolean {
  return pixels.some((p) => p.g > p.r + 22 && p.g > p.b + 14 && p.g > 65);
}

function hasRedDiffPixel(pixels: readonly SampledPixel[]): boolean {
  return pixels.some((p) => p.r > p.g + 22 && p.r > p.b + 14 && p.r > 70);
}

function hasNeutralGrayPixel(pixels: readonly SampledPixel[]): boolean {
  return pixels.some(
    (p) =>
      Math.abs(p.r - p.g) <= 24 &&
      Math.abs(p.g - p.b) <= 24 &&
      p.r >= 55 &&
      p.r <= 215,
  );
}

test.describe('xCAD M3d Dual-Channel Drawing Compare & 4-Sheet Multi-Overlay E2E', () => {
  test('1. Verifies WebGL2 pixel-level Added/Removed/Unchanged diff atop solid hatch & WIPEOUT, visibility toggles, split curtain, and hotspot jump', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    await page.goto('/?features=compare,revisions');
    await uploadBuffer(page, 'plan_v1.dxf', buildCompareVersionDxf('v1'));
    await expect(page.getByTestId('loading-indicator')).toHaveCount(0);
    await expect(page.getByTestId('btn-layout-switcher')).toBeVisible();

    await uploadBuffer(page, 'plan_v2.dxf', buildCompareVersionDxf('v2'));
    await expect(page.getByTestId('loading-indicator')).toHaveCount(0);
    await expect(page.getByTestId('left-tool-rail').locator('button')).toHaveCount(8);

    // Enter Drawing Compare (Diff Mode: defaults to base=plan_v1, target=plan_v2)
    await page.getByTestId('btn-compare-drawings').click();
    await expect(page.getByTestId('compare-overlay-panel')).toBeVisible();
    await expect(page.getByTestId('compare-sub-toolbar')).toBeVisible();

    // Wait for async PBO hotspot readback to settle
    await expect(page.getByTestId('hotspot-count-badge')).not.toHaveText('共 0 处', {
      timeout: 8000,
    });

    const toScreen = await calibrateWorldToScreen(page);

    // 1a. Added stroke (25..80, 93..94) painted ATOP shared solid floor hatch -> MUST be Green!
    const addedStrokePt = toScreen(52, 93.5);
    const addedStrokePixels = await sampleCanvasRegion(page, addedStrokePt.sx, addedStrokePt.sy, 4);
    expect(hasGreenDiffPixel(addedStrokePixels)).toBe(true);

    // 1a-fill. Added solid hatch bay (135..190, 124..134) -> MUST be Green!
    const addedFillPt = toScreen(162, 129);
    const addedFillPixels = await sampleCanvasRegion(page, addedFillPt.sx, addedFillPt.sy, 4);
    expect(hasGreenDiffPixel(addedFillPixels)).toBe(true);

    // 1b. Removed stroke (25..80, 47..48) painted ATOP shared solid floor hatch -> MUST be Red!
    const removedStrokePt = toScreen(52, 47.5);
    const removedStrokePixels = await sampleCanvasRegion(
      page,
      removedStrokePt.sx,
      removedStrokePt.sy,
      4,
    );
    expect(hasRedDiffPixel(removedStrokePixels)).toBe(true);

    // 1b-fill. Removed solid hatch bay (10..65, 124..134) -> MUST be Red!
    const removedFillPt = toScreen(37, 129);
    const removedFillPixels = await sampleCanvasRegion(page, removedFillPt.sx, removedFillPt.sy, 4);
    expect(hasRedDiffPixel(removedFillPixels)).toBe(true);

    // 1c. Unchanged shared floor slab (52, 68) & top wall band (100, 118) -> MUST be neutral Gray!
    const unchangedPt = toScreen(100, 118);
    const unchangedPixels = await sampleCanvasRegion(page, unchangedPt.sx, unchangedPt.sy, 4);
    expect(hasNeutralGrayPixel(unchangedPixels)).toBe(true);
    expect(hasGreenDiffPixel(unchangedPixels)).toBe(false);
    expect(hasRedDiffPixel(unchangedPixels)).toBe(false);

    // 1d. Unchanged WIPEOUT interior (130..175, 20..55) -> ZERO false Added/Removed blocks!
    const wipeoutPt = toScreen(152, 37);
    const wipeoutPixels = await sampleCanvasRegion(page, wipeoutPt.sx, wipeoutPt.sy, 4);
    expect(hasGreenDiffPixel(wipeoutPixels)).toBe(false);
    expect(hasRedDiffPixel(wipeoutPixels)).toBe(false);

    // Capture live full-window proof screenshot if requested
    const screenshotPath = process.env.XCAD_M3D_SCREENSHOT_PATH;
    if (screenshotPath) {
      await page.mouse.move(10, 10);
      await page.waitForTimeout(120);
      await page.screenshot({ path: screenshotPath, fullPage: true });
      const stat = await fs.stat(screenshotPath);
      expect(stat.size).toBeGreaterThan(8_000);
    }

    // 1e. Visibility toggle: hide Added channel -> green disappears on added stroke & bay
    await page.getByTestId('toggle-diff-added').setChecked(false);
    await page.waitForTimeout(80);
    const addedHiddenPixels = await sampleCanvasRegion(page, addedStrokePt.sx, addedStrokePt.sy, 3);
    expect(hasGreenDiffPixel(addedHiddenPixels)).toBe(false);
    await page.getByTestId('toggle-diff-added').setChecked(true);

    // 1f. Visibility toggle: hide Removed channel -> red disappears on removed stroke & bay
    await page.getByTestId('toggle-diff-removed').setChecked(false);
    await page.waitForTimeout(80);
    const removedHiddenPixels = await sampleCanvasRegion(
      page,
      removedStrokePt.sx,
      removedStrokePt.sy,
      3,
    );
    expect(hasRedDiffPixel(removedHiddenPixels)).toBe(false);
    await page.getByTestId('toggle-diff-removed').setChecked(true);

    // 1g. Split Curtain Mode + keyboard slider movement
    await page.getByTestId('toggle-diff-curtain').setChecked(true);
    const curtainHandle = page.getByTestId('compare-curtain-handle');
    await expect(curtainHandle).toBeVisible();
    await expect(curtainHandle).toHaveAttribute('aria-valuenow', '50');
    await curtainHandle.focus();
    await page.keyboard.press('ArrowRight');
    await expect(curtainHandle).toHaveAttribute('aria-valuenow', '52');
    await page.getByTestId('toggle-diff-curtain').setChecked(false);

    // 1h. Hotspot Navigation fly-to
    const zoomBefore = await page.getByTestId('zoom-readout').textContent();
    await page.getByTestId('btn-hotspot-next').click();
    await page.waitForTimeout(260);
    const zoomAfter = await page.getByTestId('zoom-readout').textContent();
    expect(zoomAfter).not.toBe(zoomBefore);

    expect(pageErrors).toEqual([]);
  });

  test('2. Verifies OSnap 2-point rotated + scaled registration (A1 -> A2 -> B1 -> B2) aligns transformed v2 sheet to neutral gray', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    const transformV2 = makeSimilarityTransform(1.2, 30, 60, 35);
    await page.goto('/?features=compare,revisions');
    await uploadBuffer(page, 'reg_base_v1.dxf', buildCompareVersionDxf('v1'));
    await expect(page.getByTestId('loading-indicator')).toHaveCount(0);

    await uploadBuffer(page, 'reg_rot_v2.dxf', buildCompareVersionDxf('v2', transformV2));
    await expect(page.getByTestId('loading-indicator')).toHaveCount(0);

    await page.getByTestId('btn-compare-drawings').click();
    await expect(page.getByTestId('compare-overlay-panel')).toBeVisible();
    await expect(page.getByTestId('compare-sub-toolbar')).toBeVisible();
    await page.waitForTimeout(120);

    const toScreen = await calibrateWorldToScreen(page);

    // Launch 2-point registration wizard
    await page.getByTestId('btn-compare-register-2pt').click();
    const regBanner = page.getByTestId('compare-reg-step-banner');
    await expect(regBanner).toBeVisible();
    await expect(regBanner).toContainText('A1');

    const clickWcs = async (wx: number, wy: number) => {
      const { sx, sy } = toScreen(wx, wy);
      await page.mouse.move(sx, sy);
      await page.waitForTimeout(40);
      await page.mouse.click(sx, sy);
    };

    // Pick A1 = (0, 0) and A2 = (100, 0) on Sheet A (column base endpoint, clear of right panel!)
    await clickWcs(0, 0);
    await expect(regBanner).toContainText('A2');

    await clickWcs(100, 0);
    await expect(regBanner).toContainText('B1');

    // Pick B1 = T(0, 0) and B2 = T(100, 0) on transformed Sheet B (inverse cross-sheet OSnap!)
    const b1 = transformV2(0, 0);
    const b2 = transformV2(100, 0);
    await clickWcs(b1.x, b1.y);
    await expect(regBanner).toContainText('B2');

    await clickWcs(b2.x, b2.y);
    await expect(regBanner).toHaveCount(0);
    await expect(page.getByTestId('compare-reg-error')).toHaveCount(0);

    // Alignment telemetry must recover exact inverse similarity: theta = -30.00 deg, s = 0.8333
    const telemetry = (await page.getByTestId('compare-alignment-telemetry').textContent()) ?? '';
    expect(telemetry).toContain('-30.00°');
    expect(telemetry).toContain('0.8333');

    // After registration, shared top wall (100, 118) must align to neutral gray (NOT red/green)!
    await page.waitForTimeout(120);
    const alignedWallPt = toScreen(100, 118);
    const alignedWallPixels = await sampleCanvasRegion(page, alignedWallPt.sx, alignedWallPt.sy, 4);
    expect(hasNeutralGrayPixel(alignedWallPixels)).toBe(true);
    expect(hasGreenDiffPixel(alignedWallPixels)).toBe(false);
    expect(hasRedDiffPixel(alignedWallPixels)).toBe(false);

    // And the newly added v2 stroke at (52, 93.5) in Sheet A coordinates must now align and show Green!
    const alignedAddedPt = toScreen(52, 93.5);
    const alignedAddedPixels = await sampleCanvasRegion(
      page,
      alignedAddedPt.sx,
      alignedAddedPt.sy,
      4,
    );
    expect(hasGreenDiffPixel(alignedAddedPixels)).toBe(true);

    expect(pageErrors).toEqual([]);
  });

  test('3. Verifies 4-sheet Multi-Overlay tinted translucent compositing, opacity/tint toggles, and safe tab-close cleanup', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    await page.goto('/?features=compare,revisions');
    await uploadBuffer(page, 'ov_arch_v1.dxf', buildCompareVersionDxf('v1'));
    await expect(page.getByTestId('loading-indicator')).toHaveCount(0);
    await uploadBuffer(page, 'ov_arch_v2.dxf', buildCompareVersionDxf('v2'));
    await expect(page.getByTestId('loading-indicator')).toHaveCount(0);
    await uploadBuffer(page, 'ov_hvac.dxf', buildDisciplineOverlayDxf('hvac'));
    await expect(page.getByTestId('loading-indicator')).toHaveCount(0);
    await uploadBuffer(page, 'ov_elec.dxf', buildDisciplineOverlayDxf('elec'));
    await expect(page.getByTestId('loading-indicator')).toHaveCount(0);

    await page.getByTestId('btn-compare-drawings').click();
    await expect(page.getByTestId('compare-overlay-panel')).toBeVisible();

    // Switch to Multi-Overlay tab
    await page.getByTestId('compare-tab-overlay').click();
    await expect(page.getByTestId('overlay-sheet-row-0')).toBeVisible();
    await expect(page.getByTestId('overlay-sheet-row-1')).toBeVisible();

    // Add 3rd and 4th discipline sheets up to 4/4
    await page.getByTestId('btn-overlay-add').click();
    await expect(page.getByTestId('overlay-sheet-row-2')).toBeVisible();
    await page.getByTestId('btn-overlay-add').click();
    await expect(page.getByTestId('overlay-sheet-row-3')).toBeVisible();
    await expect(page.getByTestId('compare-sub-toolbar')).toContainText('4/4');
    await expect(page.getByTestId('btn-overlay-add')).toBeDisabled();

    // Toggle tint & opacity controls on sheet 2
    const tintBtn1 = page.getByTestId('overlay-sheet-tint-1');
    await expect(tintBtn1).toContainText('染色');
    await tintBtn1.click();
    await expect(tintBtn1).toContainText('原色');
    await tintBtn1.click();
    await expect(tintBtn1).toContainText('染色');

    const opacitySlider1 = page.getByTestId('overlay-sheet-opacity-1');
    await opacitySlider1.fill('50');
    await opacitySlider1.dispatchEvent('input');

    // Verify tinted pixels from both HVAC (150, 81) and Electrical (161, 40) composite genuinely
    // by comparing live in-bounds canvas pixels BEFORE and AFTER toggling each sheet OFF and back ON.
    const toScreen = await calibrateWorldToScreen(page);
    await page.waitForTimeout(100);

    const hvacRow = page.locator('[data-testid^="overlay-sheet-row-"]', { hasText: 'ov_hvac' });
    const elecRow = page.locator('[data-testid^="overlay-sheet-row-"]', { hasText: 'ov_elec' });
    await expect(hvacRow).toHaveCount(1);
    await expect(elecRow).toHaveCount(1);

    const hvacPt = toScreen(150, 81);
    const elecPt = toScreen(161, 40);
    const hvacVisiblePixels = await sampleCanvasRegion(page, hvacPt.sx, hvacPt.sy, 4);
    const elecVisiblePixels = await sampleCanvasRegion(page, elecPt.sx, elecPt.sy, 4);

    // Toggle HVAC sheet OFF -> pixels at (150, 81) must change measurably
    const hvacVisSwitch = hvacRow.locator('[data-testid^="overlay-sheet-visible-"]');
    await hvacVisSwitch.click();
    await page.waitForTimeout(100);
    const hvacHiddenPixels = await sampleCanvasRegion(page, hvacPt.sx, hvacPt.sy, 4);
    const maxHvacDelta = hvacVisiblePixels.reduce((acc, p, idx) => {
      const q = hvacHiddenPixels[idx]!;
      return Math.max(acc, Math.abs(p.r - q.r) + Math.abs(p.g - q.g) + Math.abs(p.b - q.b));
    }, 0);
    expect(maxHvacDelta).toBeGreaterThan(25);
    await hvacVisSwitch.click();
    await page.waitForTimeout(100);

    // Toggle Electrical sheet OFF -> pixels at (161, 40) must change measurably
    const elecVisSwitch = elecRow.locator('[data-testid^="overlay-sheet-visible-"]');
    await elecVisSwitch.click();
    await page.waitForTimeout(100);
    const elecHiddenPixels = await sampleCanvasRegion(page, elecPt.sx, elecPt.sy, 4);
    const maxElecDelta = elecVisiblePixels.reduce((acc, p, idx) => {
      const q = elecHiddenPixels[idx]!;
      return Math.max(acc, Math.abs(p.r - q.r) + Math.abs(p.g - q.g) + Math.abs(p.b - q.b));
    }, 0);
    expect(maxElecDelta).toBeGreaterThan(25);
    await elecVisSwitch.click();
    await page.waitForTimeout(100);

    // Clear cache for one participating drawing via 图纸库 ⋯ -> 清空审阅缓存 -> gracefully drops to 3/4 with zero errors
    await page.getByTestId('nav-tab-library').click();
    await expect(page.getByTestId('library-refresh-btn')).toHaveAttribute('aria-busy', 'false');
    const moreBtns = page.locator('[data-testid^="library-more-"][data-in-session="true"]');
    await expect(moreBtns).toHaveCount(4);
    await moreBtns.first().click();
    await page.locator('button[role="menuitem"][data-testid^="library-clear-cache-"]').first().click();
    await expect(moreBtns).toHaveCount(3);
    await page.getByTestId('nav-tab-workbench').click();
    await expect(page.getByTestId('overlay-sheet-row-3')).toHaveCount(0);
    await expect(page.getByTestId('compare-sub-toolbar')).toContainText('3/4');

    expect(pageErrors).toEqual([]);
  });
});
