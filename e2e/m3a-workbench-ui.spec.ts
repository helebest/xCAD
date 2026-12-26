import { expect, test, type Page } from '@playwright/test';
import { buildMultiLayerDxf, buildSearchTextDxf } from './fixtures.js';

async function uploadBuffer(page: Page, name: string, buffer: Buffer): Promise<void> {
  await page.getByTestId('file-input').setInputFiles({
    name,
    mimeType: 'application/octet-stream',
    buffer,
  });
}

test.describe('xCAD M3a Semantic Workbench UI E2E', () => {
  test('1. Roving tabindex toolbar navigation (vertical left rail + horizontal top toolbar) and strict 4-tool rail', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    await page.goto('/?view=workbench');

    // Empty workbench shields drawing-dependent chrome and exposes + 添加图纸 onboarding CTA.
    await expect(page.getByTestId('left-tool-rail')).toHaveCount(0);
    await expect(page.getByTestId('coord-readout')).toHaveCount(0);
    await expect(page.getByTestId('btn-layer-manager')).toHaveCount(0);
    const emptyOpenBtn = page.getByTestId('empty-open-btn');
    await expect(emptyOpenBtn).toContainText('添加图纸');
    await expect(emptyOpenBtn).not.toHaveAttribute('aria-pressed', /.*/);
    const openBox = await emptyOpenBtn.boundingBox();
    expect(openBox).not.toBeNull();
    expect(openBox!.height).toBeGreaterThanOrEqual(27.5);

    // Horizontal top-left toolbar traversal (图纸库 <-> 审阅台)
    const libraryTab = page.getByTestId('nav-tab-library');
    const workbenchTab = page.getByTestId('nav-tab-workbench');
    await libraryTab.focus();
    await page.keyboard.press('ArrowRight');
    await expect(workbenchTab).toBeFocused();
    await page.keyboard.press('ArrowLeft');
    await expect(libraryTab).toBeFocused();

    // Load a drawing -> 8-item left rail & workbench chrome appear cleanly
    await uploadBuffer(page, 'm3a_ui_rail_nav.dxf', buildMultiLayerDxf());
    await expect(page.getByTestId('loading-indicator')).toHaveCount(0);
    await expect(page.getByTestId('btn-layout-switcher')).toBeVisible();

    const rail = page.getByTestId('left-tool-rail');
    await expect(rail).toHaveAttribute('role', 'toolbar');
    await expect(rail).toHaveAttribute('aria-orientation', 'vertical');

    const railButtons = rail.locator('button');
    await expect(railButtons).toHaveCount(8);

    // Focus first button and traverse via ArrowDown / End / Home
    const fullscreenBtn = page.getByTestId('tool-fullscreen');
    const fitBtn = page.getByTestId('tool-fit');
    const bookmarksBtn = page.getByTestId('tool-bookmarks');

    await fullscreenBtn.focus();
    await expect(fullscreenBtn).toBeFocused();

    await page.keyboard.press('ArrowDown');
    await expect(fitBtn).toBeFocused();

    await page.keyboard.press('End');
    await expect(bookmarksBtn).toBeFocused();

    await page.keyboard.press('Home');
    await expect(fullscreenBtn).toBeFocused();

    // Non-toggle action buttons MUST omit aria-pressed and maintain >= 28px hit targets.
    await expect(fitBtn).not.toHaveAttribute('aria-pressed', /.*/);
    const fitBox = await fitBtn.boundingBox();
    expect(fitBox).not.toBeNull();
    expect(fitBox!.width).toBeGreaterThanOrEqual(28);
    expect(fitBox!.height).toBeGreaterThanOrEqual(28);

    expect(pageErrors).toEqual([]);
  });

  test('2. Keyboard shortcut input-hijack guard, <=300px floating panels (>=12px edge inset), Escape isolation, and 4-theme token resolution', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    await page.goto('/');
    await uploadBuffer(page, 'm3a_ui_multi_layer.dxf', buildMultiLayerDxf());
    await expect(page.getByTestId('loading-indicator')).toHaveCount(0);
    await expect(page.getByTestId('btn-layout-switcher')).toBeVisible();

    // Single-key 'l' on canvas opens LayerPanel (<= 300px wide, >= 12px right inset)
    await page.getByTestId('cad-canvas').click({ position: { x: 420, y: 360 } });
    await page.keyboard.press('l');
    const layerPanel = page.getByTestId('layer-panel');
    await expect(layerPanel).toBeVisible();

    const layerBox = await layerPanel.boundingBox();
    const viewport = page.viewportSize()!;
    expect(layerBox).not.toBeNull();
    expect(layerBox!.width).toBeLessThanOrEqual(300.5);
    expect(viewport.width - (layerBox!.x + layerBox!.width)).toBeGreaterThanOrEqual(11.5);

    // Close icon button inside LayerPanel maintains >= 28px minimum hit target.
    const closeLayerBox = await page.getByTestId('layers-close').boundingBox();
    expect(closeLayerBox).not.toBeNull();
    expect(closeLayerBox!.width).toBeGreaterThanOrEqual(27.5);
    expect(closeLayerBox!.height).toBeGreaterThanOrEqual(27.5);

    // Capture full-window workbench screenshot when requested for visual verification
    const screenshotPath = process.env.XCAD_M3A_SCREENSHOT_PATH?.trim();
    if (screenshotPath) {
      await page.screenshot({ path: screenshotPath, fullPage: false });
    }

    // Open ContextMenu while LayerPanel is open -> renders 2-item 测量/批注 menu; first Escape closes ONLY ContextMenu (LayerPanel stays open!)
    // and focus never lands on an aria-hidden="true" element.
    await page.getByTestId('cad-canvas').click({ button: 'right', position: { x: 260, y: 240 } });
    const ctxMenu = page.getByTestId('canvas-context-menu');
    await expect(ctxMenu).toBeVisible();
    await expect(ctxMenu.getByTestId('ctx-measure')).toBeVisible();
    await expect(ctxMenu.getByTestId('ctx-markup')).toBeVisible();
    await expect(ctxMenu.getByTestId('ctx-fit')).toHaveCount(0);

    await page.keyboard.press('Escape');
    await expect(ctxMenu).toHaveCount(0);
    await expect(layerPanel).toBeVisible();
    const focusedAriaHidden = await page.evaluate(
      () => document.activeElement?.getAttribute('aria-hidden') ?? null,
    );
    expect(focusedAriaHidden).not.toBe('true');

    // Second Escape closes LayerPanel cleanly.
    await page.keyboard.press('Escape');
    await expect(layerPanel).toHaveCount(0);

    // Upload text drawing, open Search panel (<= 300px wide), and type shortcut letters inside input
    await uploadBuffer(page, 'm3a_ui_search.dxf', buildSearchTextDxf());
    await expect(page.getByTestId('loading-indicator')).toHaveCount(0);

    await page.keyboard.press('Control+f');
    const searchPanel = page.getByTestId('text-search-panel');
    await expect(searchPanel).toBeVisible();
    const searchBox = await searchPanel.boundingBox();
    expect(searchBox).not.toBeNull();
    expect(searchBox!.width).toBeLessThanOrEqual(300.5);

    const searchInput = page.getByTestId('search-input');
    await searchInput.click();
    await page.keyboard.type('zlf');
    await expect(searchInput).toHaveValue('zlf');

    // Typing 'z', 'l', 'f' inside search input MUST NOT toggle zoom-window or layer-panel
    await expect(page.getByTestId('tool-zoom-window')).toHaveAttribute('aria-pressed', 'false');
    await expect(layerPanel).toHaveCount(0);

    // Two-stage Escape: 1st Escape clears non-empty search text while keeping panel open; 2nd Escape closes panel
    await page.keyboard.press('Escape');
    await expect(searchInput).toHaveValue('');
    await expect(searchPanel).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(searchPanel).toHaveCount(0);

    // Modal PrintExportDialog blocks single-key shortcuts ('z', 'l')
    await page.getByTestId('btn-export-print').click();
    await expect(page.getByTestId('print-export-dialog')).toBeVisible();
    await page.keyboard.press('z');
    await page.keyboard.press('l');
    await expect(page.getByTestId('tool-zoom-window')).toHaveAttribute('aria-pressed', 'false');
    await expect(layerPanel).toHaveCount(0);
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('print-export-dialog')).toBeHidden();

    // Non-blocking Display Settings floating panel exposes all 3 Stitch themes (no system) with semantic tokens
    await page.getByTestId('btn-display-settings').click();
    const panel = page.getByTestId('display-settings-panel');
    await expect(panel).toBeVisible();
    await expect(page.getByTestId('theme-option-system')).toHaveCount(0);

    for (const theme of ['light', 'gray', 'dark'] as const) {
      await page.getByTestId(`theme-option-${theme}`).click();
      const tokenCheck = await page.evaluate(() => {
        const cs = getComputedStyle(document.documentElement);
        return {
          bg: cs.getPropertyValue('--color-background').trim(),
          diffAdded: cs.getPropertyValue('--color-diff-added').trim(),
          diffRemoved: cs.getPropertyValue('--color-diff-removed').trim(),
          diffUnchanged: cs.getPropertyValue('--color-diff-unchanged').trim(),
          tint1: cs.getPropertyValue('--color-sheet-tint-1').trim(),
          tint4: cs.getPropertyValue('--color-sheet-tint-4').trim(),
          metaScheme: document.querySelector('meta[name="color-scheme"]')?.getAttribute('content'),
          dataTheme: document.documentElement.getAttribute('data-theme'),
        };
      });
      expect(tokenCheck.bg.length).toBeGreaterThan(0);
      expect(tokenCheck.diffAdded.length).toBeGreaterThan(0);
      expect(tokenCheck.diffRemoved.length).toBeGreaterThan(0);
      expect(tokenCheck.diffUnchanged.length).toBeGreaterThan(0);
      expect(tokenCheck.tint1.length).toBeGreaterThan(0);
      expect(tokenCheck.tint4.length).toBeGreaterThan(0);
      if (theme === 'gray') {
        expect(tokenCheck.dataTheme).toBe('gray');
        expect(tokenCheck.metaScheme).toBe('dark');
      }
    }

    // Assert 400/500 font-weight discipline across all visible DOM elements (zero bold >= 600)
    const boldViolations = await page.evaluate(() => {
      const bad: string[] = [];
      for (const el of document.querySelectorAll('*')) {
        const fw = Number.parseInt(getComputedStyle(el).fontWeight, 10);
        if (Number.isFinite(fw) && fw >= 600) {
          bad.push(`${el.tagName}:${fw}`);
        }
      }
      return bad;
    });
    expect(boldViolations).toEqual([]);

    await page.keyboard.press('Escape');
    await expect(panel).not.toBeVisible();
    expect(pageErrors).toEqual([]);
  });

  test('3. Unified Left Rail 全屏 transient action: outward/inward icon swap, zero amber highlight, and immediate focus release on enter & click/Esc exit', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    await page.goto('/?view=workbench');
    await uploadBuffer(page, 'm3a_ui_fullscreen_ux.dxf', buildMultiLayerDxf());
    await expect(page.getByTestId('loading-indicator')).toHaveCount(0);
    await expect(page.getByTestId('left-tool-rail')).toBeVisible();

    const fsBtn = page.getByTestId('tool-fullscreen');
    const panBtn = page.getByTestId('tool-pan');
    const fsPath = fsBtn.locator('svg path');

    // 1. Initial non-fullscreen state: outward corners icon, no aria-pressed, no amber highlight, pan stays active
    await expect(fsBtn).toHaveText('全屏');
    await expect(fsBtn).toHaveAttribute('aria-label', '全屏');
    await expect(fsBtn).toHaveAttribute('data-fullscreen', 'false');
    await expect(fsBtn).not.toHaveAttribute('aria-pressed', /.*/);
    await expect(fsBtn).not.toHaveAttribute('data-active-tone', /.*/);
    await expect(fsPath).toHaveAttribute('d', /M8 3V5H4V9H2V3H8Z/);
    await expect(panBtn).toHaveAttribute('aria-pressed', 'true');

    // 2. Click 全屏 -> enters browser fullscreen, swaps to inward icon, zero amber highlight, focus released immediately
    await fsBtn.click();
    await expect.poll(() => page.evaluate(() => Boolean(document.fullscreenElement))).toBe(true);
    await expect(fsBtn).toHaveText('全屏');
    await expect(fsBtn).toHaveAttribute('aria-label', '退出全屏');
    await expect(fsBtn).toHaveAttribute('data-fullscreen', 'true');
    await expect(fsBtn).not.toHaveAttribute('aria-pressed', /.*/);
    await expect(fsBtn).not.toHaveAttribute('data-active-tone', /.*/);
    await expect(fsPath).toHaveAttribute('d', /M18 7H22V9H16V3H18V7Z/);
    await expect(panBtn).toHaveAttribute('aria-pressed', 'true');
    await expect(fsBtn).not.toBeFocused();

    // 3. Focus button while fullscreen, then exit via browser Escape / exitFullscreen -> restores outward icon & blurs focus
    await fsBtn.focus();
    await expect(fsBtn).toBeFocused();
    await page.evaluate(async () => {
      if (document.fullscreenElement) await document.exitFullscreen();
    });
    await expect.poll(() => page.evaluate(() => Boolean(document.fullscreenElement))).toBe(false);
    await expect(fsBtn).toHaveAttribute('aria-label', '全屏');
    await expect(fsBtn).toHaveAttribute('data-fullscreen', 'false');
    await expect(fsPath).toHaveAttribute('d', /M8 3V5H4V9H2V3H8Z/);
    await expect(fsBtn).not.toBeFocused();
    await expect(panBtn).toHaveAttribute('aria-pressed', 'true');

    // 4. Re-enter via click, then click 全屏 again to exit -> restores outward icon & blurs focus
    await fsBtn.click();
    await expect.poll(() => page.evaluate(() => Boolean(document.fullscreenElement))).toBe(true);
    await expect(fsBtn).toHaveAttribute('data-fullscreen', 'true');
    await fsBtn.click();
    await expect.poll(() => page.evaluate(() => Boolean(document.fullscreenElement))).toBe(false);
    await expect(fsBtn).toHaveAttribute('data-fullscreen', 'false');
    await expect(fsBtn).toHaveAttribute('aria-label', '全屏');
    await expect(fsPath).toHaveAttribute('d', /M8 3V5H4V9H2V3H8Z/);
    await expect(fsBtn).not.toBeFocused();

    expect(pageErrors).toEqual([]);
  });
});
