import fs from 'node:fs';
import path from 'node:path';
import { expect, test, type Page } from '@playwright/test';
import {
  buildAci7AndCjkDxf,
  buildDrawOrderDxf,
  buildMultiLayerDxf,
  buildPaperViewportClipDxf,
} from './fixtures.js';

const repoRoot = path.resolve(import.meta.dirname, '..');
const r2000Cp936Dwg = path.join(
  repoRoot,
  'crates',
  'xcad-dwg-sandbox',
  'tests',
  'fixtures',
  'sample_r2000_cp936.dwg',
);

interface RegionColorStats {
  total: number;
  redCount: number;
  greenCount: number;
  blueCount: number;
  brightCount: number;
  darkCount: number;
  nonBgCount: number;
  avgR: number;
  avgG: number;
  avgB: number;
}

/** Waits until no drawing/layout load is in-flight and expected title/layout is committed. */
async function waitForDrawingSettled(
  page: Page,
  expectedTitle?: string,
  expectedLayoutName?: string,
): Promise<void> {
  await expect(page.getByTestId('loading-indicator')).toHaveCount(0);
  await expect(page.getByTestId('layout-switcher')).toBeVisible();
  if (expectedTitle) {
    await expect(page.locator('[role="tab"][aria-selected="true"]')).toContainText(expectedTitle);
  }
  if (expectedLayoutName) {
    await expect(page.getByTestId('layout-readout')).toHaveText(expectedLayoutName);
  }
}

/**
 * Reads an RGBA region from the live WebGL2 `<canvas>` via 2D drawImage readback
 * (`preserveDrawingBuffer: true`) and computes driver-resilient color area stats.
 */
async function sampleCanvasRegion(
  page: Page,
  normRect: { x: number; y: number; w: number; h: number },
  bgRef: { r: number; g: number; b: number } = { r: 17, g: 19, b: 24 },
): Promise<RegionColorStats> {
  await page.evaluate(
    () =>
      new Promise<void>((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
      ),
  );

  return page.evaluate(
    ({ rect, bg }) => {
      const canvas = document.querySelector<HTMLCanvasElement>('[data-testid="cad-canvas"]');
      if (!canvas || canvas.width === 0 || canvas.height === 0) {
        throw new Error('cad-canvas is missing or zero-sized');
      }
      const scratch = document.createElement('canvas');
      scratch.width = canvas.width;
      scratch.height = canvas.height;
      const ctx = scratch.getContext('2d', { willReadFrequently: true });
      if (!ctx) throw new Error('2D scratch context unavailable');
      ctx.drawImage(canvas, 0, 0);

      const x0 = Math.max(0, Math.floor(rect.x * canvas.width));
      const y0 = Math.max(0, Math.floor(rect.y * canvas.height));
      const rw = Math.max(1, Math.min(canvas.width - x0, Math.floor(rect.w * canvas.width)));
      const rh = Math.max(1, Math.min(canvas.height - y0, Math.floor(rect.h * canvas.height)));
      const data = ctx.getImageData(x0, y0, rw, rh).data;

      let total = 0;
      let redCount = 0;
      let greenCount = 0;
      let blueCount = 0;
      let brightCount = 0;
      let darkCount = 0;
      let nonBgCount = 0;
      let sumR = 0;
      let sumG = 0;
      let sumB = 0;

      for (let i = 0; i < data.length; i += 4) {
        const r = data[i] ?? 0;
        const g = data[i + 1] ?? 0;
        const b = data[i + 2] ?? 0;
        total += 1;
        sumR += r;
        sumG += g;
        sumB += b;

        if (r > 180 && g < 80 && b < 80) redCount += 1;
        if (g > 180 && r < 80 && b < 80) greenCount += 1;
        if (b > 180 && r < 80 && g < 80) blueCount += 1;

        const luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        if (luma > 200) brightCount += 1;
        if (luma < 45) darkCount += 1;

        const dist = Math.abs(r - bg.r) + Math.abs(g - bg.g) + Math.abs(b - bg.b);
        if (dist > 30) nonBgCount += 1;
      }

      return {
        total,
        redCount,
        greenCount,
        blueCount,
        brightCount,
        darkCount,
        nonBgCount,
        avgR: sumR / Math.max(1, total),
        avgG: sumG / Math.max(1, total),
        avgB: sumB / Math.max(1, total),
      };
    },
    { rect: normRect, bg: bgRef },
  );
}

async function uploadBuffer(page: Page, name: string, buffer: Buffer): Promise<void> {
  await page.getByTestId('file-input').setInputFiles({
    name,
    mimeType: 'application/octet-stream',
    buffer,
  });
}

test.describe('xCAD M1c Real-Browser WebGL2 Workbench E2E', () => {
  test('1. WebGL2 context smoke assertion & same-origin CJK font + WASM/Server diagnostics', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    await page.goto('/');

    const hasWebGL2 = await page.evaluate(() => {
      const probe = document.createElement('canvas');
      return !!probe.getContext('webgl2');
    });
    expect(hasWebGL2).toBe(true);

    // Verify same-origin SIL OFL CJK font (`NotoSansSC-xCAD`) loads cleanly via document.fonts.
    const fontLoaded = await page.evaluate(async () => {
      await document.fonts.load('400 32px "NotoSansSC-xCAD"', '建筑平面图');
      await document.fonts.ready;
      return Array.from(document.fonts).some(
        (f) => f.family.replace(/['"]/g, '') === 'NotoSansSC-xCAD' && f.status === 'loaded',
      );
    });
    expect(fontLoaded).toBe(true);

    // Open Display Settings native <dialog> and verify live WASM + xcad-server + WebGL2 diagnostics.
    await page.getByTestId('btn-display-settings').click();
    await expect(page.getByTestId('diag-wasm')).toContainText('XCF1:v1');
    await expect(page.getByTestId('diag-server')).toContainText('ok');
    await expect(page.getByTestId('diag-server')).toContainText('XCF v1');
    await expect(page.getByTestId('diag-webgl')).toContainText('WebGL2');
    await page.keyboard.press('Escape');

    expect(pageErrors).toEqual([]);
  });

  test('2. Uploads real R2000 CP936 DWG, real DXF with isolated CJK text, and wrong-extension file', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    await page.goto('/');

    // 2A. Real R2000 CP936 Chinese DWG fixture
    expect(fs.existsSync(r2000Cp936Dwg)).toBe(true);
    await page.getByTestId('file-input').setInputFiles(r2000Cp936Dwg);
    await waitForDrawingSettled(page, 'sample_r2000_cp936.dwg');
    await expect(page.getByTestId('prim-readout')).not.toHaveText('0 图元');

    const dwgStats = await sampleCanvasRegion(page, { x: 0.1, y: 0.1, w: 0.8, h: 0.8 });
    expect(dwgStats.nonBgCount).toBeGreaterThan(20);

    // 2B. Real ASCII DXF fixture with CJK TEXT strictly above solid geometry
    await uploadBuffer(page, 'sample_cjk.dxf', buildAci7AndCjkDxf());
    await waitForDrawingSettled(page, 'sample_cjk.dxf');
    await expect(page.getByTestId('prim-readout')).not.toHaveText('0 图元');

    // Assert non-background pixels specifically on the CJK-text-only band (y=0.08..0.24, strictly above solid y>=0.42).
    const cjkOnlyBand = await sampleCanvasRegion(page, { x: 0.25, y: 0.08, w: 0.5, h: 0.18 });
    expect(cjkOnlyBand.nonBgCount).toBeGreaterThan(80);

    // 2C. Wrong-extension file (ASCII DXF content named `.dwg` — magic sniffing must succeed!)
    await uploadBuffer(page, 'disguised_dxf_as.dwg', buildDrawOrderDxf());
    await waitForDrawingSettled(page, 'disguised_dxf_as.dwg');
    await expect(page.getByTestId('error-banner')).toHaveCount(0);
    const wrongExtStats = await sampleCanvasRegion(page, { x: 0.2, y: 0.2, w: 0.6, h: 0.6 });
    expect(wrongExtStats.nonBgCount).toBeGreaterThan(500);

    expect(pageErrors).toEqual([]);
  });

  test('3. Adjacent draw_order (k vs k+1) deterministic depth occlusion (Blue submitted BEFORE Red)', async ({
    page,
  }) => {
    await page.goto('/');
    await uploadBuffer(page, 'draw_order.dxf', buildDrawOrderDxf());
    await waitForDrawingSettled(page, 'draw_order.dxf');

    // Center region [45%..55%, 45%..55%] is covered by BOTH Red (k, submitted 2nd) and Blue (k+1, submitted 1st).
    // Blue (k+1) MUST deterministically occlude Red (k) via DEPTH_TEST + drawOrderToNdcZ!
    const center = await sampleCanvasRegion(page, { x: 0.45, y: 0.45, w: 0.1, h: 0.1 });
    expect(center.blueCount).toBeGreaterThan(center.total * 0.8);
    expect(center.redCount).toBe(0);

    // Outer ring strictly inside Red [0..100] and outside Blue [25..75] MUST remain purely Red.
    const outerRed = await sampleCanvasRegion(page, { x: 0.27, y: 0.45, w: 0.06, h: 0.1 });
    expect(outerRed.redCount).toBeGreaterThan(outerRed.total * 0.8);
    expect(outerRed.blueCount).toBe(0);
  });

  test('4. Dark/light background switch triggers ACI 7 auto-inversion pixel delta', async ({
    page,
  }) => {
    await page.goto('/');
    await uploadBuffer(page, 'aci7_cjk.dxf', buildAci7AndCjkDxf());
    await waitForDrawingSettled(page, 'aci7_cjk.dxf');

    // Solid occupies lower half [10..90, 10..70] -> sample center of solid at y=0.62..0.74.
    const darkBgCorner = await sampleCanvasRegion(page, { x: 0.02, y: 0.82, w: 0.06, h: 0.08 });
    const darkSolid = await sampleCanvasRegion(page, { x: 0.42, y: 0.62, w: 0.12, h: 0.12 });
    expect(darkBgCorner.darkCount).toBeGreaterThan(darkBgCorner.total * 0.9);
    expect(darkSolid.brightCount).toBeGreaterThan(darkSolid.total * 0.8);

    // Switch to light theme via Display Settings dialog.
    await page.getByTestId('btn-display-settings').click();
    await page.getByTestId('theme-option-light').click();
    await page.keyboard.press('Escape');

    // In light theme: corner background is bright, ACI 7 solid inverted to dark!
    const lightBgCorner = await sampleCanvasRegion(
      page,
      { x: 0.02, y: 0.82, w: 0.06, h: 0.08 },
      { r: 248, g: 249, b: 250 },
    );
    const lightSolid = await sampleCanvasRegion(
      page,
      { x: 0.42, y: 0.62, w: 0.12, h: 0.12 },
      { r: 248, g: 249, b: 250 },
    );
    expect(lightBgCorner.brightCount).toBeGreaterThan(lightBgCorner.total * 0.9);
    expect(lightSolid.darkCount).toBeGreaterThan(lightSolid.total * 0.8);
  });

  test('5. Instant Layer UBO visibility toggle removes and restores layer pixels', async ({
    page,
  }) => {
    await page.goto('/');
    await uploadBuffer(page, 'multi_layer.dxf', buildMultiLayerDxf());
    await waitForDrawingSettled(page, 'multi_layer.dxf');

    const initial = await sampleCanvasRegion(page, { x: 0.15, y: 0.15, w: 0.7, h: 0.7 });
    expect(initial.redCount).toBeGreaterThan(500);
    expect(initial.greenCount).toBeGreaterThan(500);

    await page.getByTestId('btn-layer-manager').click();
    await page.getByTestId('layer-toggle-LAYER_RED').click();

    const afterHide = await sampleCanvasRegion(page, { x: 0.15, y: 0.15, w: 0.7, h: 0.7 });
    expect(afterHide.redCount).toBe(0);
    expect(afterHide.greenCount).toBeGreaterThan(500);

    await page.getByTestId('layer-toggle-LAYER_RED').click();
    const afterShow = await sampleCanvasRegion(page, { x: 0.15, y: 0.15, w: 0.7, h: 0.7 });
    expect(afterShow.redCount).toBeGreaterThan(500);
    expect(afterShow.greenCount).toBeGreaterThan(500);
  });

  test('6. Rectangular & non-rectangular VPC0 paper-space viewport Stencil clipping (0 pixel spill)', async ({
    page,
  }) => {
    await page.goto('/');
    await uploadBuffer(page, 'paper_viewport_clip.dxf', buildPaperViewportClipDxf());
    await waitForDrawingSettled(page, 'paper_viewport_clip.dxf');

    const paperBtn = page.locator('[data-testid="layout-switcher"] button').nth(1);
    await expect(paperBtn).toBeVisible();
    const paperName = (await paperBtn.textContent())?.trim() ?? 'Layout1';
    await paperBtn.click();
    await waitForDrawingSettled(page, 'paper_viewport_clip.dxf', paperName);

    const insideRectVp = await sampleCanvasRegion(page, { x: 0.22, y: 0.45, w: 0.06, h: 0.1 });
    expect(insideRectVp.redCount).toBeGreaterThan(insideRectVp.total * 0.8);

    const betweenVps = await sampleCanvasRegion(page, { x: 0.47, y: 0.45, w: 0.06, h: 0.1 });
    expect(betweenVps.redCount).toBe(0);

    const insideTriVp = await sampleCanvasRegion(page, { x: 0.73, y: 0.58, w: 0.05, h: 0.06 });
    expect(insideTriVp.redCount).toBeGreaterThan(insideTriVp.total * 0.8);

    // Strictly inside VP3 bounding box [150..250, 0..100] yet strictly outside VPC0 triangle clip polygon: ZERO red spill!
    const outsideTriLeft = await sampleCanvasRegion(page, { x: 0.6, y: 0.28, w: 0.03, h: 0.04 });
    const outsideTriRight = await sampleCanvasRegion(page, { x: 0.87, y: 0.28, w: 0.03, h: 0.04 });
    expect(outsideTriLeft.redCount).toBe(0);
    expect(outsideTriRight.redCount).toBe(0);
  });

  test('7. Malformed drawing upload shows graceful error UI and subsequent valid upload renders cleanly', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    await page.goto('/');

    await uploadBuffer(page, 'corrupted.dwg', Buffer.from('NOT_A_VALID_CAD_PAYLOAD_12345'));
    await expect(page.getByTestId('error-banner')).toBeVisible();

    await uploadBuffer(page, 'recovery.dxf', buildDrawOrderDxf());
    await waitForDrawingSettled(page, 'recovery.dxf');
    await expect(page.getByTestId('error-banner')).toHaveCount(0);
    const stats = await sampleCanvasRegion(page, { x: 0.45, y: 0.45, w: 0.1, h: 0.1 });
    expect(stats.blueCount).toBeGreaterThan(stats.total * 0.8);

    expect(pageErrors).toEqual([]);
  });

  test('8. Keyboard navigation (Tab/Esc), context menu, and 390px responsive multi-layout usability', async ({
    page,
  }) => {
    await page.goto('/');
    await uploadBuffer(page, 'multi_layout_390.dxf', buildPaperViewportClipDxf());
    await waitForDrawingSettled(page, 'multi_layout_390.dxf');

    // Keyboard Tab focuses interactive chrome cleanly.
    await page.keyboard.press('Tab');
    const focusedTag = await page.evaluate(() => document.activeElement?.tagName ?? '');
    expect(['BUTTON', 'INPUT']).toContain(focusedTag);

    // Canvas right-click opens context menu and Escape dismisses it.
    await page.getByTestId('cad-canvas').click({ button: 'right', position: { x: 200, y: 200 } });
    await expect(page.getByTestId('canvas-context-menu')).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('canvas-context-menu')).toHaveCount(0);

    // Display Settings native <dialog> opens and Escape dismisses it.
    await page.getByTestId('btn-display-settings').click();
    await expect(page.getByTestId('display-settings-dialog')).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('display-settings-dialog')).not.toBeVisible();

    // Responsive 390x844 viewport with loaded multi-layout drawing:
    // - zero horizontal overflow
    // - explicit accessible names on icon-collapsed buttons
    // - single-line rail labels (no orphan wrapped characters!)
    await page.setViewportSize({ width: 390, height: 844 });
    const metrics = await page.evaluate(() => {
      const railLabels = Array.from(document.querySelectorAll('.rail-label')).map((el) => ({
        text: el.textContent ?? '',
        height: el.getBoundingClientRect().height,
      }));
      return {
        scrollW: document.documentElement.scrollWidth,
        clientW: document.documentElement.clientWidth,
        canvasRect: document
          .querySelector('[data-testid="cad-canvas"]')
          ?.getBoundingClientRect()
          .toJSON(),
        railLabels,
      };
    });
    expect(metrics.scrollW).toBeLessThanOrEqual(metrics.clientW);
    expect(metrics.canvasRect.width).toBeGreaterThanOrEqual(350);
    expect(metrics.canvasRect.height).toBeGreaterThanOrEqual(700);
    for (const lbl of metrics.railLabels) {
      // Single-line 11px label height stays well under 22px (no orphan char line-wrap).
      expect(lbl.height).toBeLessThan(22);
    }

    await expect(page.getByRole('button', { name: '图层管理' })).toBeVisible();
    await expect(page.getByRole('button', { name: '显示设置' })).toBeVisible();
    await expect(page.getByTestId('layout-switcher')).toBeVisible();
    await expect(page.getByTestId('tool-fit')).toBeVisible();
    await expect(page.getByTestId('status-capsule')).toBeVisible();
  });
});
