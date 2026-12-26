import fs from 'node:fs';
import path from 'node:path';
import { expect, test, type Page } from '@playwright/test';
import {
  buildAci7AndCjkDxf,
  buildCompanionRasterClipDxf,
  buildDisplaySettingsDxf,
  buildDrawOrderDxf,
  buildMinimapQuadrantsDxf,
  buildMultiLayerDxf,
  buildPaperViewportClipDxf,
  buildProgressiveTiledDxf,
  buildSearchTextDxf,
  buildSolidPng,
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
  await expect(page.getByTestId('btn-layout-switcher')).toBeVisible();
  if (expectedTitle) {
    await expect(page.getByTestId('active-drawing-title')).toContainText(expectedTitle);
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

    // Standalone / lands on Drawing Library (图纸库) by default, with theme-only Display Settings in topbar.
    await expect(page.getByTestId('drawing-library-view')).toBeVisible();
    await page.getByTestId('btn-display-settings').click();
    await expect(page.getByTestId('display-settings-panel')).toBeVisible();
    await expect(page.getByTestId('theme-option-gray')).toBeVisible();
    await expect(page.getByTestId('toggle-lineweight')).toHaveCount(0);
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('display-settings-panel')).toHaveCount(0);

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

    // Switch to empty 审阅台 (no active drawing) -> 设置 MUST match 图纸库 theme-only panel (strictly 3 themes, no system).
    await page.getByTestId('nav-tab-workbench').click();
    await page.getByTestId('btn-display-settings').click();
    await expect(page.getByTestId('display-settings-panel')).toBeVisible();
    await expect(page.getByTestId('theme-option-dark')).toBeVisible();
    await expect(page.getByTestId('theme-option-light')).toBeVisible();
    await expect(page.getByTestId('theme-option-gray')).toBeVisible();
    await expect(page.getByTestId('theme-option-system')).toHaveCount(0);
    await expect(page.getByTestId('toggle-lineweight')).toHaveCount(0);
    await expect(page.getByTestId('toggle-show-text')).toHaveCount(0);
    await expect(page.getByTestId('toggle-show-minimap')).toHaveCount(0);
    await expect(page.getByTestId('toggle-show-ucs-icon')).toHaveCount(0);
    await expect(page.getByTestId('view-rotation-0')).toHaveCount(0);
    await expect(page.getByTestId('toggle-watermark')).toHaveCount(0);
    await expect(page.getByTestId('diagnostics-disclosure')).toHaveCount(0);
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('display-settings-panel')).toHaveCount(0);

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
    await expect(page.getByTestId('prim-readout')).not.toHaveText('0');

    // With an active drawing loaded in 审阅台, 设置 opens in full mode (canvas display controls visible, system diagnostics omitted).
    const healthResp = await page.request.get('/api/v1/health');
    expect(healthResp.ok()).toBe(true);
    const healthJson = (await healthResp.json()) as { status: string; xcfVersion: number };
    expect(healthJson.status).toBe('ok');
    expect(healthJson.xcfVersion).toBe(1);

    await page.getByTestId('btn-display-settings').click();
    await expect(page.getByTestId('display-settings-panel')).toBeVisible();
    await expect(page.getByTestId('toggle-lineweight')).toBeVisible();
    await expect(page.getByTestId('diagnostics-disclosure')).toHaveCount(0);
    await expect(page.getByTestId('diag-wasm')).toHaveCount(0);
    await expect(page.getByTestId('diag-server')).toHaveCount(0);
    await expect(page.getByTestId('diag-webgl')).toHaveCount(0);
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('display-settings-panel')).toHaveCount(0);

    const dwgStats = await sampleCanvasRegion(page, { x: 0.1, y: 0.1, w: 0.8, h: 0.8 });
    expect(dwgStats.nonBgCount).toBeGreaterThan(20);

    // 2B. Real ASCII DXF fixture with CJK TEXT strictly above solid geometry
    await uploadBuffer(page, 'sample_cjk.dxf', buildAci7AndCjkDxf());
    await waitForDrawingSettled(page, 'sample_cjk.dxf');
    await expect(page.getByTestId('prim-readout')).not.toHaveText('0');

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

    await page.getByTestId('btn-layout-switcher').click();
    await expect(page.getByTestId('layout-panel')).toBeVisible();
    const paperBtn = page.locator('[data-testid="layout-panel"] [role="option"]').nth(1);
    await expect(paperBtn).toBeVisible();
    const paperName = (await paperBtn.textContent())?.trim() ?? 'Layout1';
    await paperBtn.click();
    await page.keyboard.press('Escape');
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

    // Canvas right-click opens 2-item context menu (测量/批注) and Escape dismisses it.
    await page.getByTestId('cad-canvas').click({ button: 'right', position: { x: 200, y: 200 } });
    const ctxMenu = page.getByTestId('canvas-context-menu');
    await expect(ctxMenu).toBeVisible();
    await expect(ctxMenu.getByTestId('ctx-measure')).toBeVisible();
    await expect(ctxMenu.getByTestId('ctx-markup')).toBeVisible();
    await expect(ctxMenu.getByTestId('ctx-fit')).toHaveCount(0);
    await page.keyboard.press('Escape');
    await expect(ctxMenu).toHaveCount(0);

    // Zoom-window right-click exits directly back to Pan without opening context menu.
    await page.getByTestId('tool-zoom-window').click();
    await expect(page.getByTestId('tool-zoom-window')).toHaveAttribute('aria-pressed', 'true');
    await page.getByTestId('cad-canvas').click({ button: 'right', position: { x: 220, y: 220 } });
    await expect(ctxMenu).toHaveCount(0);
    await expect(page.getByTestId('tool-zoom-window')).toHaveAttribute('aria-pressed', 'false');
    await expect(page.getByTestId('tool-pan')).toHaveAttribute('aria-pressed', 'true');

    // Non-blocking Display Settings floating panel opens and Escape dismisses it.
    await page.getByTestId('btn-display-settings').click();
    await expect(page.getByTestId('display-settings-panel')).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('display-settings-panel')).not.toBeVisible();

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

    await expect(page.getByRole('button', { name: '布局', exact: true })).toBeVisible();
    await expect(page.getByRole('button', { name: '图层', exact: true })).toBeVisible();
    await expect(page.getByRole('button', { name: '设置', exact: true })).toBeVisible();
    await expect(page.getByTestId('btn-layout-switcher')).toBeVisible();
    await expect(page.getByTestId('tool-fit')).toBeVisible();
    await expect(page.getByTestId('status-capsule')).toBeVisible();
  });
});

test.describe('xCAD M2d Complete Pure-Viewing Workbench E2E', () => {
  test('9. Multi-file batch upload, top tab strip switching, close tab, and single-WebGL2-context grid overview (B-01/B-02)', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    await page.goto('/');

    // Batch upload 2 drawings at once via <input type="file" multiple>.
    await page.getByTestId('file-input').setInputFiles([
      { name: 'batch_draw_order.dxf', mimeType: 'application/octet-stream', buffer: buildDrawOrderDxf() },
      { name: 'batch_multi_layer.dxf', mimeType: 'application/octet-stream', buffer: buildMultiLayerDxf() },
    ]);

    await waitForDrawingSettled(page, 'batch_multi_layer.dxf');
    await expect(page.getByTestId('drawing-tab-strip')).toHaveCount(0);

    // Active drawing is batch_multi_layer.dxf -> has green solid on right.
    const multiLayerSample = await sampleCanvasRegion(page, { x: 0.15, y: 0.15, w: 0.7, h: 0.7 });
    expect(multiLayerSample.greenCount).toBeGreaterThan(500);

    // Record live WebGL2 <canvas> DOM reference before switching views to prove instance reuse.
    await page.evaluate(() => {
      (window as unknown as { __xcadCanvasRef?: Element | null }).__xcadCanvasRef =
        document.querySelector('[data-testid="cad-canvas"]');
    });

    // Switch to 图纸库 (v2.0.0 dual-view architecture) -> both drawings listed with ZERO extra WebGL2 canvases!
    await page.getByTestId('nav-tab-library').click();
    await expect(page.getByTestId('drawing-library-view')).toBeVisible();
    const libraryRows = page.locator('[data-testid^="library-row-"]');
    const sessionMoreBtns = page.locator('[data-testid^="library-more-"][data-in-session="true"]');
    await expect(sessionMoreBtns).toHaveCount(2);
    await expect(libraryRows.filter({ hasText: 'batch_draw_order.dxf' }).first()).toBeVisible();
    await expect(libraryRows.filter({ hasText: 'batch_multi_layer.dxf' }).first()).toBeVisible();

    // Assert strictly 1 WebGL2 canvas across the entire document and 2D thumbnail snapshot rendered in 图纸库.
    await expect(page.locator('[data-testid="drawing-library-view"] img')).toHaveCount(1);
    const canvasCount = await page.evaluate(() => {
      const lib = document.querySelector('[data-testid="drawing-library-view"]');
      return {
        libCanvases: lib ? lib.querySelectorAll('canvas').length : -1,
        libImages: lib ? lib.querySelectorAll('img').length : 0,
        totalCanvases: document.querySelectorAll('[data-testid="cad-canvas"]').length,
      };
    });
    expect(canvasCount.libCanvases).toBe(0);
    expect(canvasCount.libImages).toBeGreaterThanOrEqual(1);
    expect(canvasCount.totalCanvases).toBe(1);

    // Exercise Grid <-> List toggle (7 honest columns including 图纸大小) & search filter in DrawingLibraryView
    await page.getByTestId('library-view-list').click();
    await expect(page.getByTestId('library-list-view')).toBeVisible();
    await expect(page.locator('[data-testid="library-list-view"] thead th')).toHaveText([
      '图纸名称',
      '图纸大小',
      '版本',
      '布局数',
      '批注数',
      '更新时间',
      '操作',
    ]);
    await page.getByTestId('library-search-input').fill('batch_draw_order.dxf');
    await expect(libraryRows.filter({ hasText: 'batch_draw_order.dxf' }).first()).toBeVisible();
    await page.getByTestId('library-search-clear').click();
    await page.getByTestId('library-view-grid').click();
    await expect(page.getByTestId('library-grid-view')).toBeVisible();

    // Verify topbar 设置 uses unified 外观主题 label
    await page.getByTestId('btn-display-settings').click();
    await expect(page.getByTestId('display-settings-panel')).toContainText('外观主题');
    await expect(page.getByTestId('display-settings-panel')).not.toContainText('界面主题');
    await page.keyboard.press('Escape');

    // Exercise custom Stitch upward Page-Size Listbox on FIRST open via keyboard (12 -> ArrowDown+Enter -> 20) and mouse (-> 50)
    await page.getByTestId('library-page-size-trigger').click();
    await expect(page.getByTestId('library-page-size-option-12')).toBeFocused();
    await page.keyboard.press('ArrowDown');
    await expect(page.getByTestId('library-page-size-option-20')).toBeFocused();
    await page.keyboard.press('Enter');
    await expect(page.getByTestId('library-page-size-trigger')).toContainText('20 条/页');
    await page.getByTestId('library-page-size-trigger').click();
    await expect(page.getByTestId('library-page-size-option-50')).toBeVisible();
    await page.getByTestId('library-page-size-option-50').click();
    await expect(page.getByTestId('library-page-size-trigger')).toContainText('50 条/页');

    // Exercise 添加图纸 UploadDrawingDialog open/close
    await page.getByTestId('btn-add-drawing').click();
    await expect(page.getByTestId('upload-drawing-dialog')).toBeVisible();
    await page.getByTestId('btn-close-upload-dialog').click();
    await expect(page.getByTestId('upload-drawing-dialog')).not.toBeVisible();

    // Open batch_draw_order.dxf from 图纸库 -> switches to 审阅台 reusing the exact same WebGL2 <canvas> instance.
    await libraryRows
      .filter({ hasText: 'batch_draw_order.dxf' })
      .first()
      .locator('[data-testid^="library-open-"]')
      .click();
    await expect(page.getByTestId('drawing-library-view')).toHaveCount(0);
    await waitForDrawingSettled(page, 'batch_draw_order.dxf');
    const sameCanvasReused = await page.evaluate(() => {
      const ref = (window as unknown as { __xcadCanvasRef?: Element | null }).__xcadCanvasRef;
      return Boolean(ref) && document.querySelector('[data-testid="cad-canvas"]') === ref;
    });
    expect(sameCanvasReused).toBe(true);
    const drawOrderSample = await sampleCanvasRegion(page, { x: 0.45, y: 0.45, w: 0.1, h: 0.1 });
    expect(drawOrderSample.blueCount).toBeGreaterThan(drawOrderSample.total * 0.8);

    // Return to 图纸库 and switch back to batch_multi_layer.dxf.
    await page.getByTestId('nav-tab-library').click();
    await libraryRows
      .filter({ hasText: 'batch_multi_layer.dxf' })
      .first()
      .locator('[data-testid^="library-open-"]')
      .click();
    await expect(page.getByTestId('drawing-library-view')).toHaveCount(0);
    await waitForDrawingSettled(page, 'batch_multi_layer.dxf');

    // Clear cache for the inactive drawing in 图纸库 via ⋯ -> 清空审阅缓存 -> 1 in-session drawing remains and stays in 图纸库 view.
    await page.getByTestId('nav-tab-library').click();
    await expect(page.getByTestId('library-refresh-btn')).toHaveAttribute('aria-busy', 'false');
    await libraryRows
      .filter({ hasText: 'batch_draw_order.dxf' })
      .first()
      .locator('[data-testid^="library-more-"]')
      .click();
    await page.locator('button[role="menuitem"][data-testid^="library-clear-cache-"]').first().click();
    await expect(sessionMoreBtns).toHaveCount(1);
    await expect(page.getByTestId('drawing-library-view')).toBeVisible();

    // Cleared cloud record still renders uniform ⋯ button, offering 更新版本 and 删除图纸 (zero 暂无可执行操作)
    await libraryRows
      .filter({ hasText: 'batch_draw_order.dxf' })
      .first()
      .locator('[data-testid^="library-more-"]')
      .click();
    await expect(
      page.locator('button[role="menuitem"][data-testid^="library-update-version-"]').first(),
    ).toContainText('更新版本');
    await expect(
      page.locator('button[role="menuitem"][data-testid^="library-delete-drawing-"]').first(),
    ).toContainText('删除图纸');
    await expect(page.locator('[data-testid^="library-more-empty-"]')).toHaveCount(0);

    // Clicking 更新版本 opens UploadDrawingDialog in 更新图纸版本 mode, closing cleanly on Escape
    await page
      .locator('button[role="menuitem"][data-testid^="library-update-version-"]')
      .first()
      .click();
    await expect(page.getByTestId('upload-drawing-dialog')).toBeVisible();
    await expect(page.locator('#upload-drawing-dialog-title')).toHaveText('更新图纸版本');
    await expect(page.getByTestId('btn-confirm-upload')).toContainText('确认更新');
    await page.getByTestId('btn-cancel-upload').click();
    await expect(page.getByTestId('upload-drawing-dialog')).not.toBeVisible();

    // Clicking 删除图纸 opens confirmation dialog and permanently deletes the cleared cloud drawing
    await libraryRows
      .filter({ hasText: 'batch_draw_order.dxf' })
      .first()
      .locator('[data-testid^="library-more-"]')
      .click();
    await page
      .locator('button[role="menuitem"][data-testid^="library-delete-drawing-"]')
      .first()
      .click();
    await expect(page.getByTestId('library-delete-drawing-confirm-dialog')).toBeVisible();
    await page.getByTestId('library-delete-drawing-confirm-btn').click();
    await expect(page.getByTestId('library-delete-drawing-confirm-dialog')).not.toBeVisible();
    await expect(libraryRows.filter({ hasText: 'batch_draw_order.dxf' })).toHaveCount(0);

    expect(pageErrors).toEqual([]);
  });

  test('10. Progressive LOD0 first-paint, Hilbert tile completion, and cross-viewport Pass-2 occlusion', async ({
    page,
  }) => {
    test.setTimeout(90_000);
    const pageErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    const tileRequests: string[] = [];
    page.on('request', (req) => {
      if (req.url().includes('/tiles/') && req.url().endsWith('/xcf')) {
        tileRequests.push(req.url());
      }
    });

    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto('/');
    await uploadBuffer(page, 'progressive_320k.dxf', buildProgressiveTiledDxf());
    await waitForDrawingSettled(page, 'progressive_320k.dxf', 'Model');

    // Verify progressive LOD0 + Hilbert tile streaming activates and mounts all visible tiles!
    const tileReadout = page.getByTestId('tile-progress-readout');
    await expect(tileReadout).toBeVisible({ timeout: 25_000 });
    await expect
      .poll(
        async () => {
          const text = (await tileReadout.textContent()) ?? '';
          const m = text.match(/(\d+)\/(\d+)/);
          if (!m) return false;
          const mounted = Number(m[1]);
          const total = Number(m[2]);
          return total > 0 && mounted === total;
        },
        { timeout: 30_000 },
      )
      .toBe(true);
    expect(tileRequests.length).toBeGreaterThan(0);

    // Both LOD0 backbone (Blue) and streamed Hilbert tiles (Green) are rendered on canvas.
    const fullView = await sampleCanvasRegion(page, { x: 0.1, y: 0.1, w: 0.8, h: 0.8 });
    expect(fullView.blueCount).toBeGreaterThan(200);
    expect(fullView.greenCount).toBeGreaterThan(50);

    // Switch to Paper Space (Layout1) via LayoutPanel -> Paper-Space Pass-2 translucent Red MUST blend ON TOP of
    // Model-Space Pass-2 translucent Green over Blue across viewports!
    await page.getByTestId('btn-layout-switcher').click();
    await expect(page.getByTestId('layout-panel')).toBeVisible();
    const paperBtn = page.locator('[data-testid="layout-panel"] [role="option"]').nth(1);
    await expect(paperBtn).toBeVisible();
    const paperName = (await paperBtn.textContent())?.trim() ?? 'Layout1';
    await paperBtn.click();
    await page.keyboard.press('Escape');
    await waitForDrawingSettled(page, 'progressive_320k.dxf', paperName);

    const centerPaper = await sampleCanvasRegion(page, { x: 0.47, y: 0.47, w: 0.06, h: 0.06 });
    expect(centerPaper.avgR).toBeGreaterThan(170);
    expect(centerPaper.avgR).toBeGreaterThan(centerPaper.avgG * 2);
    expect(centerPaper.avgR).toBeGreaterThan(centerPaper.avgB * 2);

    // Surrounding model viewport inside model-space translucent Green [400..1800] shows blended Green+Blue (low Red).
    const surroundVp = await sampleCanvasRegion(page, { x: 0.34, y: 0.47, w: 0.04, h: 0.06 });
    expect(surroundVp.avgG).toBeGreaterThan(70);
    expect(surroundVp.avgB).toBeGreaterThan(70);
    expect(surroundVp.avgR).toBeLessThan(30);

    expect(pageErrors).toEqual([]);
  });

  test('11. Eye-care gray theme (#252a32 + color-scheme: dark), showLineweight toggle, and text toggle hiding both SHX and TTF with topbar override dot (B-07/B-10)', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    await page.goto('/');
    await uploadBuffer(page, 'display_settings.dxf', buildDisplaySettingsDxf());
    await waitForDrawingSettled(page, 'display_settings.dxf');

    // Open Display Settings and switch to eye-care gray theme.
    await page.getByTestId('btn-display-settings').click();
    await page.getByTestId('theme-option-gray').click();

    // Verify <meta name="color-scheme"> is strictly 'dark' (NEVER 'gray') while data-theme is 'gray'.
    const themeAttrs = await page.evaluate(() => ({
      dataTheme: document.documentElement.getAttribute('data-theme'),
      metaScheme: document.querySelector('meta[name="color-scheme"]')?.getAttribute('content'),
      computedScheme: getComputedStyle(document.documentElement).colorScheme,
    }));
    expect(themeAttrs.dataTheme).toBe('gray');
    expect(themeAttrs.metaScheme).toBe('dark');
    expect(themeAttrs.computedScheme).toBe('dark');

    await page.keyboard.press('Escape');

    // Sample empty canvas corner and verify slate engineering gray #252a32 (RGB 37, 42, 50).
    const grayBg = await sampleCanvasRegion(
      page,
      { x: 0.02, y: 0.82, w: 0.06, h: 0.08 },
      { r: 37, g: 42, b: 50 },
    );
    expect(Math.abs(grayBg.avgR - 37)).toBeLessThanOrEqual(5);
    expect(Math.abs(grayBg.avgG - 42)).toBeLessThanOrEqual(5);
    expect(Math.abs(grayBg.avgB - 50)).toBeLessThanOrEqual(5);

    const grayRef = { r: 37, g: 42, b: 50 };

    // Measure thick red line pixels with showLineweight OFF (1px hairline) vs ON (1.0x CAD lineweight).
    await page.getByTestId('btn-display-settings').click();
    await expect(page.getByTestId('lineweight-scale-slider')).toHaveCount(0);
    await page.getByTestId('toggle-lineweight').uncheck();
    await page.keyboard.press('Escape');
    const thinLine = await sampleCanvasRegion(page, { x: 0.25, y: 0.68, w: 0.5, h: 0.28 }, grayRef);

    await page.getByTestId('btn-display-settings').click();
    await page.getByTestId('toggle-lineweight').check();
    await page.keyboard.press('Escape');
    const thickLine = await sampleCanvasRegion(page, { x: 0.25, y: 0.68, w: 0.5, h: 0.28 }, grayRef);
    expect(thickLine.redCount).toBeGreaterThan(thinLine.redCount);

    // Verify both SHX (green middle band) and TTF (white top band) are visible before toggling off.
    const shxBefore = await sampleCanvasRegion(page, { x: 0.2, y: 0.35, w: 0.6, h: 0.26 }, grayRef);
    const ttfBefore = await sampleCanvasRegion(page, { x: 0.2, y: 0.04, w: 0.6, h: 0.28 }, grayRef);
    expect(shxBefore.greenCount).toBeGreaterThan(30);
    expect(ttfBefore.nonBgCount).toBeGreaterThan(40);
    await expect(page.getByTestId('display-settings-override-dot')).toHaveCount(0);

    // Toggle showText OFF -> BOTH SHX strokes AND TTF glyphs disappear simultaneously and topbar override dot appears!
    await page.getByTestId('btn-display-settings').click();
    await page.getByTestId('toggle-show-text').uncheck();
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('display-settings-override-dot')).toBeVisible();

    const shxHidden = await sampleCanvasRegion(page, { x: 0.2, y: 0.35, w: 0.6, h: 0.26 }, grayRef);
    const ttfHidden = await sampleCanvasRegion(page, { x: 0.2, y: 0.04, w: 0.6, h: 0.28 }, grayRef);
    expect(shxHidden.greenCount).toBe(0);
    expect(ttfHidden.nonBgCount).toBe(0);

    // Toggle showText back ON -> BOTH reappear and override dot clears!
    await page.getByTestId('btn-display-settings').click();
    await page.getByTestId('toggle-show-text').check();
    await expect(page.getByTestId('display-settings-override-dot')).toHaveCount(0);
    await page.keyboard.press('Escape');

    const shxRestored = await sampleCanvasRegion(page, { x: 0.2, y: 0.35, w: 0.6, h: 0.26 }, grayRef);
    const ttfRestored = await sampleCanvasRegion(page, { x: 0.2, y: 0.04, w: 0.6, h: 0.28 }, grayRef);
    expect(shxRestored.greenCount).toBeGreaterThan(30);
    expect(ttfRestored.nonBgCount).toBeGreaterThan(40);

    expect(pageErrors).toEqual([]);
  });

  test('12. 4:3 minimap click and pointer-drag panning synchronization (B-11)', async ({ page }) => {
    const pageErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    await page.goto('/');
    await uploadBuffer(page, 'minimap_quadrants.dxf', buildMinimapQuadrantsDxf());
    await waitForDrawingSettled(page, 'minimap_quadrants.dxf');

    const minimap = page.getByTestId('minimap-overlay');
    await expect(minimap).toBeVisible();
    const box = await minimap.boundingBox();
    expect(box).not.toBeNull();
    expect(Math.abs(box!.width / box!.height - 4 / 3)).toBeLessThan(0.06);

    // Zoom in at canvas center so the viewport only shows one quadrant at a time.
    const canvasBox = (await page.getByTestId('cad-canvas').boundingBox())!;
    await page.mouse.move(canvasBox.x + canvasBox.width / 2, canvasBox.y + canvasBox.height / 2);
    for (let i = 0; i < 8; i += 1) {
      await page.mouse.wheel(0, -180);
    }

    // Click bottom-left of minimap (RED quadrant [0..100, 0..100]).
    const miniBox = (await page.getByTestId('minimap-canvas').boundingBox())!;
    await page.mouse.click(miniBox.x + miniBox.width * 0.16, miniBox.y + miniBox.height * 0.82);
    const redQuad = await sampleCanvasRegion(page, { x: 0.35, y: 0.35, w: 0.3, h: 0.3 });
    expect(redQuad.redCount).toBeGreaterThan(500);
    expect(redQuad.blueCount).toBe(0);

    // Drag across minimap to top-right (BLUE quadrant [300..400, 200..300]).
    await page.mouse.move(miniBox.x + miniBox.width * 0.16, miniBox.y + miniBox.height * 0.82);
    await page.mouse.down();
    await page.mouse.move(miniBox.x + miniBox.width * 0.84, miniBox.y + miniBox.height * 0.18, {
      steps: 8,
    });
    await page.mouse.up();

    const blueQuad = await sampleCanvasRegion(page, { x: 0.35, y: 0.35, w: 0.3, h: 0.3 });
    expect(blueQuad.blueCount).toBeGreaterThan(500);
    expect(blueQuad.redCount).toBe(0);

    // Minimap toggle in Display Settings hides and restores minimap.
    await page.getByTestId('btn-display-settings').click();
    await page.getByTestId('toggle-show-minimap').uncheck();
    await page.keyboard.press('Escape');
    await expect(minimap).toHaveCount(0);

    await page.getByTestId('btn-display-settings').click();
    await page.getByTestId('toggle-show-minimap').check();
    await page.keyboard.press('Escape');
    await expect(minimap).toBeVisible();

    expect(pageErrors).toEqual([]);
  });

  test('13. Ctrl+F lazy search.xcf CJK/Latin search, smooth fly-to camera focus, and CHR0 parallelogram highlight (B-12)', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    const searchUrls: string[] = [];
    page.on('request', (req) => {
      if (req.url().endsWith('/search.xcf')) {
        searchUrls.push(req.url());
      }
    });

    await page.goto('/');
    await uploadBuffer(page, 'search_text.dxf', buildSearchTextDxf());
    await waitForDrawingSettled(page, 'search_text.dxf');

    // Verify search.xcf is NOT fetched before opening Search!
    expect(searchUrls.length).toBe(0);

    const zoomBefore = (await page.getByTestId('zoom-readout').textContent())?.trim() ?? '100%';

    // Press Ctrl+F to open Search Panel (single-focus highlights 查找 and clears 平移) and lazily fetch search.xcf.
    await page.keyboard.press('Control+f');
    await expect(page.getByTestId('text-search-panel')).toBeVisible();
    await expect(page.getByTestId('tool-search')).toHaveAttribute('aria-pressed', 'true');
    await expect(page.getByTestId('tool-pan')).toHaveAttribute('aria-pressed', 'false');
    await expect(page.getByTestId('search-count')).toHaveCount(0);
    await expect(page.getByTestId('search-prev')).toHaveCount(0);
    await expect(page.getByTestId('search-next')).toHaveCount(0);
    await expect(page.getByTestId('search-case-toggle')).toHaveCount(0);
    await expect.poll(() => searchUrls.length).toBeGreaterThanOrEqual(1);

    // Search CJK + Latin substring on rotated/oblique text.
    await page.getByTestId('search-input').fill('轴网A-01');
    await expect(page.getByTestId('search-results-list').locator('li')).toHaveCount(1);
    await expect(page.getByTestId('search-result-0')).toContainText('轴网A-01');
    await page.getByTestId('search-result-0').click();

    // Smooth flyToRteBbox zooms in significantly and draws CHR0 parallelograms on the 2D overlay canvas!
    await expect
      .poll(async () => (await page.getByTestId('zoom-readout').textContent())?.trim())
      .not.toBe(zoomBefore);

    const highlightCheck = await page.evaluate(() => {
      const overlay = document.querySelector<HTMLCanvasElement>(
        '[data-testid="search-highlight-canvas"]',
      );
      if (!overlay) return { count: 0, nonZeroAlpha: 0 };
      const ctx = overlay.getContext('2d', { willReadFrequently: true });
      if (!ctx) return { count: 0, nonZeroAlpha: 0 };
      const data = ctx.getImageData(0, 0, overlay.width, overlay.height).data;
      let nonZeroAlpha = 0;
      for (let i = 3; i < data.length; i += 4) {
        if ((data[i] ?? 0) > 10) nonZeroAlpha += 1;
      }
      return {
        count: Number(overlay.getAttribute('data-highlight-count') ?? '0'),
        nonZeroAlpha,
      };
    });
    expect(highlightCheck.count).toBeGreaterThanOrEqual(6);
    expect(highlightCheck.nonZeroAlpha).toBeGreaterThan(100);

    // Optional full-window showcase screenshot when requested via env var.
    const screenshotPath = process.env.XCAD_E2E_SCREENSHOT_PATH?.trim();
    if (screenshotPath) {
      await page.screenshot({ path: screenshotPath, fullPage: false });
    }

    // Verify case-insensitive Latin search ("beam-b12") also matches "BEAM-B12-STRUCT" and Enter steps results cleanly.
    await page.getByTestId('search-input').fill('beam-b12');
    await expect(page.getByTestId('search-results-list').locator('li')).toHaveCount(1);
    await expect(page.getByTestId('search-result-0')).toContainText('BEAM-B12-STRUCT');
    await page.getByTestId('search-input').press('Enter');

    // F4: TextSearchPanel anchors at left=90px aligned to left-tool-rail top edge on desktop
    const railBox = (await page.getByTestId('left-tool-rail').boundingBox())!;
    const searchBox = (await page.getByTestId('text-search-panel').boundingBox())!;
    expect(Math.round(searchBox.x)).toBe(90);
    expect(Math.abs(Math.round(searchBox.y) - Math.round(railBox.y))).toBeLessThanOrEqual(1);

    // Two-stage Escape: 1st Escape clears non-empty search text while keeping panel open; 2nd Escape closes panel
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('search-input')).toHaveValue('');
    await expect(page.getByTestId('text-search-panel')).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('text-search-panel')).toHaveCount(0);
    await expect(page.getByTestId('tool-pan')).toHaveAttribute('aria-pressed', 'true');
    await expect(page.getByTestId('tool-search')).toHaveAttribute('aria-pressed', 'false');

    expect(pageErrors).toEqual([]);
  });

  test('14. Companion PNG raster upload (same-batch + Stage-2 missing hot-bind) with polygonal Stencil clip rendering (2.4 IMG0)', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    await page.goto('/');

    const greenPng = buildSolidPng(32, 32, 0, 230, 0, 255);
    const bluePng = buildSolidPng(32, 32, 0, 0, 230, 255);

    // Stage 1: upload DXF + batch_green.png together (leaving stage2_blue.png missing).
    await page.getByTestId('file-input').setInputFiles([
      {
        name: 'companion_clip.dxf',
        mimeType: 'application/octet-stream',
        buffer: buildCompanionRasterClipDxf(),
      },
      { name: 'batch_green.png', mimeType: 'image/png', buffer: greenPng },
    ]);
    await waitForDrawingSettled(page, 'companion_clip.dxf');

    // Missing images banner MUST announce stage2_blue.png!
    await expect(page.getByTestId('missing-images-banner')).toBeVisible();
    await expect(page.getByTestId('missing-images-banner')).toContainText('stage2_blue.png');

    // Wait until Stage-1 green texture uploads and renders inside Image 1's polygonal triangle clip!
    await expect
      .poll(
        async () => {
          const insideTri = await sampleCanvasRegion(page, { x: 0.28, y: 0.56, w: 0.06, h: 0.08 });
          return insideTri.greenCount;
        },
        { timeout: 15_000 },
      )
      .toBeGreaterThan(200);

    // Inside Image 1's top-left corner [0..100, 0..100] yet strictly OUTSIDE the triangle clip: ZERO green spill!
    const outsideTriCorner = await sampleCanvasRegion(page, { x: 0.12, y: 0.25, w: 0.04, h: 0.05 });
    expect(outsideTriCorner.greenCount).toBe(0);

    // Image 2 region on the right [120..220, 0..100] has ZERO blue before Stage-2 upload.
    const rightBefore = await sampleCanvasRegion(page, { x: 0.65, y: 0.42, w: 0.12, h: 0.16 });
    expect(rightBefore.blueCount).toBe(0);

    // Stage 2: upload missing stage2_blue.png via companion-file-input -> hot-binds with ZERO XCF re-encode!
    await page.getByTestId('companion-file-input').setInputFiles([
      { name: 'stage2_blue.png', mimeType: 'image/png', buffer: bluePng },
    ]);
    await expect(page.getByTestId('missing-images-banner')).toHaveCount(0);

    await expect
      .poll(
        async () => {
          const rightAfter = await sampleCanvasRegion(page, { x: 0.65, y: 0.42, w: 0.12, h: 0.16 });
          return rightAfter.blueCount;
        },
        { timeout: 15_000 },
      )
      .toBeGreaterThan(500);

    expect(pageErrors).toEqual([]);
  });

  test('15. Stitch workbench shell alignment: static filename [v1], LayoutPanel, 3-theme 设置, simplified 捕捉, circular avatar & 0px bottom telemetry width jitter', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto('/');
    await uploadBuffer(page, 'stitch_shell_check.dxf', buildPaperViewportClipDxf());
    await waitForDrawingSettled(page, 'stitch_shell_check.dxf', 'Model');

    // 1. Center topbar: pure static filename [v1], zero horizontal layout tablist or legacy triggers
    await expect(page.getByTestId('layout-switcher')).toHaveCount(0);
    await expect(page.getByTestId('btn-compare-drawings')).toHaveCount(0);
    await expect(page.getByTestId('btn-revision-history')).toHaveCount(0);
    await expect(page.getByTestId('active-drawing-version')).toHaveText('[v1]');

    // 2. Right topbar: 4 equal-spaced 2-char buttons + circular 28x28 avatar
    await expect(page.getByTestId('btn-layout-switcher')).toHaveText('布局');
    await expect(page.getByTestId('btn-layer-manager')).toHaveText('图层');
    await expect(page.getByTestId('layer-count-badge')).toHaveCount(0);
    await expect(page.getByTestId('btn-export-print')).toHaveText('导出');
    await expect(page.getByTestId('btn-display-settings')).toHaveText('设置');

    const avatarBox = await page.getByTestId('btn-reviewer-identity').boundingBox();
    expect(avatarBox).not.toBeNull();
    expect(Math.round(avatarBox!.width)).toBe(28);
    expect(Math.round(avatarBox!.height)).toBe(28);

    // 3. Simplified OSnap capsule & zero 待实现 inside SnapSettingsPanel
    const shotsDir = process.env.XCAD_PR1_SHOTS_DIR?.trim() ?? '';
    if (shotsDir) {
      fs.mkdirSync(shotsDir, { recursive: true });
    }
    await page.mouse.move(620, 440);
    await page.waitForTimeout(80);

    await expect(page.getByTestId('btn-osnap-toggle')).toHaveText('捕捉');
    await expect(page.getByTestId('osnap-status-text')).toHaveCount(0);
    await page.getByTestId('btn-osnap-settings').click();
    await expect(page.getByTestId('snap-settings-panel')).toBeVisible();
    await expect(page.getByTestId('osnap-upcoming-disclosure')).toHaveCount(0);
    if (shotsDir) {
      await page.screenshot({
        path: path.join(shotsDir, 'pr1_osnap_telemetry_dark.png'),
        fullPage: false,
      });
    }
    await page.keyboard.press('Escape');

    // 4. Bottom telemetry bar: 0 px width jitter while sweeping pointer across canvas and switching layouts
    const measureCapsuleWidth = async () => {
      const box = await page.getByTestId('status-capsule').boundingBox();
      expect(box).not.toBeNull();
      return box!.width;
    };
    const wInitial = await measureCapsuleWidth();
    for (const [x, y] of [
      [300, 300],
      [620, 440],
      [980, 260],
      [1100, 620],
    ] as const) {
      await page.mouse.move(x, y);
      await page.waitForTimeout(30);
      const wNow = await measureCapsuleWidth();
      expect(Math.abs(wNow - wInitial)).toBeLessThanOrEqual(0.5);
    }

    // 5. Open LayoutPanel -> switch to second layout -> width stays identical (0 px jitter)
    await page.getByTestId('btn-layout-switcher').click();
    await expect(page.getByTestId('layout-panel')).toBeVisible();
    await expect(page.locator('#layout-panel-title')).toHaveText('布局列表');
    if (shotsDir) {
      await page.screenshot({
        path: path.join(shotsDir, 'pr1_layout_panel_dark.png'),
        fullPage: false,
      });
    }
    const paperOpt = page.locator('[data-testid="layout-panel"] [role="option"]').nth(1);
    const paperName = ((await paperOpt.textContent()) ?? '').trim();
    await paperOpt.click();
    await waitForDrawingSettled(page, 'stitch_shell_check.dxf', paperName);
    const wAfterLayoutSwitch = await measureCapsuleWidth();
    expect(Math.abs(wAfterLayoutSwitch - wInitial)).toBeLessThanOrEqual(0.5);

    // 5b. Layout readout keeps flex middle-ellipsis (not block) and collapses cleanly across 360..1920 with zero clipped readouts
    const layoutDisplay = await page.getByTestId('layout-readout').evaluate((el) => {
      return window.getComputedStyle(el).display;
    });
    expect(layoutDisplay).toBe('flex');

    const sweepWidths = [1920, 1440, 1366, 1280, 1024, 860, 640, 390, 360];
    for (const width of sweepWidths) {
      await page.setViewportSize({ width, height: 800 });
      await page.waitForTimeout(40);
      const metrics = await page.evaluate(() => {
        const footer = document.querySelector<HTMLElement>('[data-testid="status-capsule"]');
        if (!footer) return null;
        const fRect = footer.getBoundingClientRect();
        const readouts = Array.from(
          footer.querySelectorAll<HTMLElement>('[data-testid$="-readout"]'),
        );
        const clipped: string[] = [];
        const visibleIds: string[] = [];
        for (const el of readouts) {
          const style = window.getComputedStyle(el);
          const rect = el.getBoundingClientRect();
          if (style.display === 'none' || style.visibility === 'hidden' || rect.width === 0) {
            continue;
          }
          const id = el.getAttribute('data-testid') ?? 'unknown';
          visibleIds.push(id);
          if (rect.left < fRect.left - 0.5 || rect.right > fRect.right + 0.5) {
            clipped.push(
              `${id}(${Math.round(rect.left)}-${Math.round(rect.right)} vs ${Math.round(fRect.left)}-${Math.round(fRect.right)})`,
            );
          }
        }
        return {
          scrollW: footer.scrollWidth,
          clientW: footer.clientWidth,
          clipped,
          visibleIds,
        };
      });
      expect(metrics, `status-capsule missing at ${width}px`).not.toBeNull();
      expect(
        metrics!.scrollW,
        `footer overflow at ${width}px: scrollW=${metrics!.scrollW} > clientW=${metrics!.clientW}`,
      ).toBeLessThanOrEqual(metrics!.clientW);
      expect(metrics!.clipped, `clipped readouts at ${width}px`).toEqual([]);
      expect(metrics!.visibleIds, `X/Y coords missing at ${width}px`).toEqual(
        expect.arrayContaining(['coord-x-readout', 'coord-y-readout']),
      );
    }
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.waitForTimeout(60);

    // 6. LayerPanel renamed to 图层列表 with zero Xref tab
    await page.getByTestId('btn-layer-manager').click();
    await expect(page.getByTestId('layer-panel')).toBeVisible();
    await expect(page.locator('#layer-panel-title')).toHaveText('图层列表');
    await expect(page.getByTestId('layer-tab-xrefs')).toHaveCount(0);
    if (shotsDir) {
      await page.screenshot({
        path: path.join(shotsDir, 'pr1_layer_panel_dark.png'),
        fullPage: false,
      });
    }

    // 7. DisplaySettingsPanel renamed to 设置 with strictly 3 themes
    await page.getByTestId('btn-display-settings').click();
    await expect(page.getByTestId('display-settings-panel')).toBeVisible();
    await expect(page.locator('#display-settings-title')).toHaveText('设置');
    await expect(page.getByTestId('theme-option-system')).toHaveCount(0);
    if (shotsDir) {
      await page.getByTestId('theme-option-dark').click();
      await page.waitForTimeout(120);
      await page.screenshot({
        path: path.join(shotsDir, 'pr1_settings_dark.png'),
        fullPage: false,
      });
      await page.getByTestId('theme-option-light').click();
      await page.waitForTimeout(120);
      await page.screenshot({
        path: path.join(shotsDir, 'pr1_settings_light.png'),
        fullPage: false,
      });
      await page.getByTestId('theme-option-gray').click();
      await page.waitForTimeout(120);
      await page.screenshot({
        path: path.join(shotsDir, 'pr1_settings_gray.png'),
        fullPage: false,
      });
      await page.getByTestId('theme-option-dark').click();
    }

    expect(pageErrors).toEqual([]);
  });

  test('16. Stitch v2 Add Drawing modal: auto-upload + thumbnail persistence + cancel rollback + confirm lands in 图纸库', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    await page.setViewportSize({ width: 1280, height: 1024 });
    await page.goto('/');
    await expect(page.getByTestId('drawing-library-view')).toBeVisible();

    // 1. Open 添加图纸 modal from 图纸库 -> verify Stitch v2 shell & zero 待实现
    await page.getByTestId('btn-add-drawing').click();
    const dialog = page.getByTestId('upload-drawing-dialog');
    await expect(dialog).toBeVisible();
    await expect(dialog).not.toContainText('待实现');
    await expect(page.getByTestId('upload-dropzone')).toContainText('拖拽图纸到此处，或点击上传');
    await expect(page.getByTestId('upload-dropzone')).toContainText('支持 DWG / DXF，最大 100 MB');
    await expect(page.getByTestId('btn-confirm-upload')).toBeDisabled();

    // 2. Upload a DXF, wait for auto-upload + thumbnail -> 解析完成, then click 取消 -> zero ghost drawings on server!
    const rollbackName = `rollback_modal_${Date.now()}.dxf`;
    await page.getByTestId('upload-dialog-file-input').setInputFiles({
      name: rollbackName,
      mimeType: 'application/dxf',
      buffer: buildDrawOrderDxf(),
    });
    await expect(page.getByTestId('upload-queue-heading')).toHaveText('待添加图纸：1');
    await expect(page.getByTestId('upload-file-queue')).toContainText('解析完成', {
      timeout: 15_000,
    });
    await expect(page.getByTestId('btn-confirm-upload')).toBeEnabled();

    const deletePromise = page.waitForResponse(
      (res) =>
        res.request().method() === 'DELETE' &&
        res.url().includes('/api/v1/drawings/') &&
        (res.status() === 204 || res.status() === 404),
    );
    await page.getByTestId('btn-cancel-upload').click();
    await deletePromise;
    await expect(dialog).not.toBeVisible();

    const listAfterCancel = await page.evaluate(async () => {
      const res = await fetch('/api/v1/drawings');
      return (await res.json()) as Array<{ title: string }>;
    });
    expect(listAfterCancel.some((d) => d.title === rollbackName)).toBe(false);

    // 3. Switch to empty 审阅台, open 添加图纸 from empty-prompt, upload DXF, click 确认 -> unconditionally lands in 图纸库 with persisted thumbnail!
    await page.getByTestId('nav-tab-workbench').click();
    await expect(page.getByTestId('empty-prompt')).toBeVisible();
    await page.getByTestId('empty-open-btn').click();
    await expect(dialog).toBeVisible();

    const confirmName = `confirmed_thumb_${Date.now()}.dxf`;
    await page.getByTestId('upload-dialog-file-input').setInputFiles({
      name: confirmName,
      mimeType: 'application/dxf',
      buffer: buildMultiLayerDxf(),
    });
    await expect(page.getByTestId('upload-file-queue')).toContainText('解析完成', {
      timeout: 15_000,
    });
    await expect(page.getByTestId('btn-confirm-upload')).toBeEnabled();
    await page.getByTestId('btn-confirm-upload').click();

    await expect(dialog).not.toBeVisible();
    await expect(page.getByTestId('drawing-library-view')).toBeVisible();
    const confirmedCard = page
      .locator('[data-testid^="library-row-"]')
      .filter({ hasText: confirmName })
      .first();
    await expect(confirmedCard).toBeVisible({ timeout: 10_000 });
    await expect(confirmedCard.locator('img')).toBeVisible({ timeout: 10_000 });

    // 4. Reload (F5) -> persisted cloud thumbnail loads cleanly from GET /api/v1/drawings/{id}/thumbnail
    await page.reload();
    await expect(page.getByTestId('drawing-library-view')).toBeVisible();
    const reloadedCard = page
      .locator('[data-testid^="library-row-"]')
      .filter({ hasText: confirmName })
      .first();
    await expect(reloadedCard).toBeVisible({ timeout: 10_000 });
    const reloadedImg = reloadedCard.locator('img');
    await expect(reloadedImg).toBeVisible({ timeout: 10_000 });
    await expect
      .poll(async () => reloadedImg.evaluate((el: HTMLImageElement) => el.naturalWidth))
      .toBeGreaterThan(0);

    expect(pageErrors).toEqual([]);
  });
});
