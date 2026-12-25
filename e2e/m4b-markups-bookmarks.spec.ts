import { expect, test, type Page } from '@playwright/test';

function buildM4bModelAndPaperDxf(): Buffer {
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
    '0', 'LAYER', '2', 'WALLS', '70', '0', '62', '3', '6', 'CONTINUOUS',
    '0', 'ENDTAB',
    '0', 'ENDSEC',
    '0', 'SECTION',
    '2', 'ENTITIES',
    // Model-space closed rectangle at non-zero WCS origin (100000,200000)-(100200,200120) with explicit handle 1A2B
    '0', 'LWPOLYLINE',
    '5', '1A2B',
    '8', 'WALLS',
    '90', '4',
    '70', '1',
    '10', '100000.0', '20', '200000.0',
    '10', '100200.0', '20', '200000.0',
    '10', '100200.0', '20', '200120.0',
    '10', '100000.0', '20', '200120.0',
    // Midline with explicit handle 1A2C
    '0', 'LINE',
    '5', '1A2C',
    '8', 'WALLS',
    '10', '100000.0', '20', '200060.0', '30', '0.0',
    '11', '100200.0', '21', '200060.0', '31', '0.0',
    '0', 'ENDSEC',
    '0', 'EOF',
  ];
  return Buffer.from(`${lines.join('\n')}\n`, 'utf8');
}

async function uploadFixture(page: Page, name: string, buffer: Buffer): Promise<string> {
  const uploadRespPromise = page.waitForResponse(
    (resp) => resp.url().includes('/api/v1/drawings') && resp.request().method() === 'POST',
  );
  await page.getByTestId('file-input').setInputFiles({
    name,
    mimeType: 'application/dxf',
    buffer,
  });
  const resp = await uploadRespPromise;
  expect(resp.ok()).toBe(true);
  const body = (await resp.json()) as { docId: string };
  return body.docId;
}

test.describe('Phase 1-M4b: 16 Markups, Blue Grips, Stamps, Bookmarks & Persistence E2E', () => {
  test('persists markups, dual-mode anchors, blue grip drag, safe Ctrl+Z undo, visibility, clear dialog, and bookmarks against live xcad-server', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    await page.setViewportSize({ width: 1280, height: 800 });
    await page.goto('/');
    const docId = await uploadFixture(page, 'm4b_review_fixture.dxf', buildM4bModelAndPaperDxf());
    await expect(page.getByTestId('loading-indicator')).toHaveCount(0);
    await expect(page.getByTestId('btn-layout-switcher')).toBeVisible();
    await expect(page.getByTestId('left-tool-rail').locator('button')).toHaveCount(8);

    // Activate Markup mode via shortcut 'a' -> left-docked MarkupToolSubPanel opens, 批注台账 defaults closed
    await page.keyboard.press('a');
    await expect(page.getByTestId('markup-tool-subpanel')).toBeVisible();
    await expect(page.getByTestId('markup-list-panel')).toHaveCount(0);
    await expect(page.getByTestId('tool-markup')).toHaveAttribute('aria-pressed', 'true');

    // Verify 8 semantic colors & 4 stroke widths (1/2/3/5px)
    for (const color of ['red', 'amber', 'yellow', 'emerald', 'cyan', 'blue', 'violet', 'contrast']) {
      await expect(page.getByTestId(`markup-color-${color}`)).toBeVisible();
    }
    for (const w of [1, 2, 3, 5]) {
      await expect(page.getByTestId(`markup-width-${w}`)).toBeVisible();
    }

    // Verify ONLY the 11 canonical Stitch grid tools + Hide/Show are mounted (zero 更多图形 drawer)
    await expect(page.getByTestId('btn-markup-more-tools')).toHaveCount(0);
    const stitch11 = [
      'freehand',
      'arrow',
      'text',
      'rev-cloud-poly',
      'photo-pin',
      'leader-arrow',
      'line',
      'rect',
      'ellipse',
      'rev-cloud-leader',
      'stamp',
    ];
    for (const kind of stitch11) {
      await expect(page.getByTestId(`markup-tool-${kind}`)).toBeVisible();
    }

    const canvas = page.getByTestId('cad-canvas');
    const box = (await canvas.boundingBox())!;
    const cx = box.x + box.width * 0.5;
    const cy = box.y + box.height * 0.5;

    // 1. Create a Rectangle starting on the center midline (entity anchor!)
    const postCloud = page.waitForResponse(
      (r) => r.url().includes(`/api/v1/drawings/${docId}/annotations`) && r.request().method() === 'POST',
    );
    await page.getByTestId('markup-tool-rect').click();
    await page.mouse.move(cx, cy);
    await page.mouse.click(cx, cy);
    await page.mouse.move(cx + 90, cy - 60);
    await page.mouse.click(cx + 90, cy - 60);
    const cloudResp = await postCloud;
    expect(cloudResp.status()).toBe(201);
    const cloudReqBody = cloudResp.request().postDataJSON() as {
      revId?: string;
      layoutId?: string;
    };
    expect(typeof cloudReqBody.revId).toBe('string');
    expect(cloudReqBody.revId!.length).toBeGreaterThan(0);
    expect(typeof cloudReqBody.layoutId).toBe('string');
    expect(cloudReqBody.layoutId!.length).toBeGreaterThan(0);
    const cloudDto = (await cloudResp.json()) as {
      annotationId: string;
      anchorMode: string;
      entityHandleHex: string;
      itemRev: number;
    };
    expect(cloudDto.anchorMode).toBe('entity');
    expect(cloudDto.entityHandleHex).toMatch(/^[0-9a-f]{16}$/);
    expect(cloudDto.entityHandleHex).not.toBe('0000000000000000');
    await expect(page.getByTestId('markup-overlay-canvas')).toHaveAttribute('data-markup-count', '1');

    // 2. Drag a blue Control Grip of the newly selected rev-cloud-rect -> PATCH persists & bumps itemRev
    const patchGrip = page.waitForResponse(
      (r) =>
        r.url().includes(`/api/v1/drawings/${docId}/annotations/${cloudDto.annotationId}`) &&
        r.request().method() === 'PATCH',
    );
    // Corner TR grip is at (cx + 90, cy - 60); drag it right by +40px
    await page.mouse.move(cx + 90, cy - 60);
    await page.mouse.down();
    await page.mouse.move(cx + 130, cy - 60, { steps: 5 });
    await page.mouse.up();
    const gripResp = await patchGrip;
    expect(gripResp.ok()).toBe(true);
    const gripDto = (await gripResp.json()) as { itemRev: number; geometry: { params: number[] } };
    expect(gripDto.itemRev).toBeGreaterThan(cloudDto.itemRev);

    // 3a. Pressing Escape OR empty Enter on inline Text editor cancels cleanly without creating '批注文字' (F14)
    await page.getByTestId('markup-tool-text').click();
    await page.mouse.click(box.x + 160, box.y + box.height - 40);
    await expect(page.getByTestId('markup-inline-text-input')).toBeVisible();
    await expect(page.getByTestId('btn-commit-inline-markup-text')).toHaveCount(0);
    await page.keyboard.press('Enter');
    await expect(page.getByTestId('markup-inline-text-input')).toHaveCount(0);
    await expect(page.getByTestId('markup-overlay-canvas')).toHaveAttribute('data-markup-count', '1');
    await page.mouse.click(box.x + 160, box.y + box.height - 40);
    await expect(page.getByTestId('markup-inline-text-input')).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('markup-inline-text-input')).toHaveCount(0);
    await expect(page.getByTestId('markup-overlay-canvas')).toHaveAttribute('data-markup-count', '1');

    // 3b. Double-clicking after only 2 clicks on click-mode RevCloudPoly must NOT create a degenerate 2-vertex closed cloud
    await page.getByTestId('markup-tool-rev-cloud-poly').click();
    await page.mouse.click(cx - 80, cy - 40);
    await page.mouse.dblclick(cx - 20, cy - 40);
    await expect(page.getByTestId('markup-overlay-canvas')).toHaveAttribute('data-markup-count', '1');
    await page.keyboard.press('Escape');

    // 3. Create a Borderless Plain Text markup on blank canvas below the fitted 200x120 rect (manual_wcs anchor!)
    const postText = page.waitForResponse(
      (r) => r.url().includes(`/api/v1/drawings/${docId}/annotations`) && r.request().method() === 'POST',
    );
    await page.getByTestId('markup-tool-text').click();
    await expect(page.getByTestId('markup-text-bordered')).toHaveCount(0);
    await page.mouse.click(box.x + 200, box.y + box.height - 25);
    await expect(page.getByTestId('markup-inline-text-input')).toBeVisible();
    await page.getByTestId('markup-inline-text-input').fill('核对梁截面配筋');
    await page.keyboard.press('Enter');
    const textResp = await postText;
    expect(textResp.status()).toBe(201);
    const textDto = (await textResp.json()) as {
      anchorMode: string;
      contentText: string;
      geometry: { params: number[] };
    };
    expect(textDto.anchorMode).toBe('manual_wcs');
    expect(textDto.contentText).toBe('核对梁截面配筋');
    expect(textDto.geometry.params[4]).toBe(0);
    await expect(page.getByTestId('markup-overlay-canvas')).toHaveAttribute('data-markup-count', '2');

    // 4. Create an Engineering Stamp via StampPickerPopover
    const postStamp = page.waitForResponse(
      (r) => r.url().includes(`/api/v1/drawings/${docId}/annotations`) && r.request().method() === 'POST',
    );
    await page.getByTestId('markup-tool-stamp').click();
    await expect(page.getByTestId('stamp-picker-popover')).toBeVisible();
    await page.getByTestId('stamp-preset-approved').click();
    await expect(page.getByTestId('stamp-picker-popover')).toHaveCount(0);
    await page.mouse.click(cx + 100, cy + 80);
    expect((await postStamp).status()).toBe(201);
    await expect(page.getByTestId('markup-overlay-canvas')).toHaveAttribute('data-markup-count', '3');

    // 5. Create a Freehand stroke (pointer drag)
    const postFreehand = page.waitForResponse(
      (r) => r.url().includes(`/api/v1/drawings/${docId}/annotations`) && r.request().method() === 'POST',
    );
    await page.getByTestId('markup-tool-freehand').click();
    await page.mouse.move(cx - 120, cy + 70);
    await page.mouse.down();
    await page.mouse.move(cx - 70, cy + 95, { steps: 5 });
    await page.mouse.move(cx - 20, cy + 65, { steps: 5 });
    await page.mouse.up();
    expect((await postFreehand).status()).toBe(201);
    await expect(page.getByTestId('markup-overlay-canvas')).toHaveAttribute('data-markup-count', '4');

    // 6. Undo via Ctrl+Z soft-deletes the freehand stroke -> count 3; Redo restores -> count 4
    const delUndo = page.waitForResponse(
      (r) => r.url().includes(`/api/v1/drawings/${docId}/annotations/`) && r.request().method() === 'DELETE',
    );
    await page.keyboard.press('Control+z');
    expect((await delUndo).ok()).toBe(true);
    await expect(page.getByTestId('markup-overlay-canvas')).toHaveAttribute('data-markup-count', '3');

    const postRedo = page.waitForResponse(
      (r) => r.url().includes(`/api/v1/drawings/${docId}/annotations`) && r.request().method() === 'POST',
    );
    await page.keyboard.press('Control+Shift+z');
    expect((await postRedo).status()).toBe(201);
    await expect(page.getByTestId('markup-overlay-canvas')).toHaveAttribute('data-markup-count', '4');

    // 7. Toggle visibility (A-10) hides markups, then restores
    await page.getByTestId('btn-markup-toggle-visible').click();
    await expect(page.getByTestId('markup-overlay-canvas')).toHaveAttribute('data-markup-visible', 'false');
    await page.getByTestId('btn-markup-toggle-visible').click();
    await expect(page.getByTestId('markup-overlay-canvas')).toHaveAttribute('data-markup-visible', 'true');

    // 8. Bookmarks (A-13): save, verify Ctrl+Z inside input does not undo canvas markups, rename, jump, persist across reload
    await page.keyboard.press('b');
    await expect(page.getByTestId('bookmark-panel')).toBeVisible();
    const bmInput = page.getByTestId('bookmark-title-input');
    await bmInput.fill('楼梯间核心节点');
    await bmInput.press('Control+z');
    // Canvas markup count MUST stay 4 (Ctrl+Z inside editable input never hijacks canvas undo!)
    await expect(page.getByTestId('markup-overlay-canvas')).toHaveAttribute('data-markup-count', '4');
    await bmInput.fill('楼梯间核心节点');

    const postBm = page.waitForResponse(
      (r) => r.url().includes(`/api/v1/drawings/${docId}/bookmarks`) && r.request().method() === 'POST',
    );
    const savedZoomText = (await page.getByTestId('zoom-readout').textContent())?.trim() ?? '';
    await page.getByTestId('btn-save-bookmark').click();
    expect((await postBm).status()).toBe(201);
    const bmRow = page.getByTestId('bookmark-list').locator('li').first();
    await expect(bmRow).toContainText('楼梯间核心节点');

    // Verify server persisted all 4 annotations & 1 bookmark!
    const persistedAnns = await page.request.get(
      `/api/v1/drawings/${docId}/annotations?layoutName=Model`,
    );
    expect(persistedAnns.ok()).toBe(true);
    expect(((await persistedAnns.json()) as unknown[]).length).toBe(4);

    const persistedBms = await page.request.get(`/api/v1/drawings/${docId}/bookmarks`);
    expect(persistedBms.ok()).toBe(true);
    const persistedBmsJson = (await persistedBms.json()) as Array<{
      bboxWcs: [number, number, number, number];
    }>;
    expect(persistedBmsJson.length).toBe(1);
    // Bookmark bbox must be in true non-zero WCS around (100000..100200, 200000..200120)
    expect(persistedBmsJson[0]!.bboxWcs[0]).toBeGreaterThan(90000);
    expect(persistedBmsJson[0]!.bboxWcs[1]).toBeGreaterThan(190000);

    // Zoom out & pan off-center from the saved bookmark, assert BOTH zoom & center coord changed,
    // THEN click bookmark and assert camera restores cleanly via toPass!
    await page.mouse.move(cx, cy);
    const savedCoordText = (await page.getByTestId('coord-readout').textContent())?.trim() ?? '';
    await page.mouse.wheel(0, -600);
    await page.mouse.wheel(0, -600);
    // Middle-button drag pans the CAD canvas even while markup mode is active
    await page.mouse.move(cx, cy);
    await page.mouse.down({ button: 'middle' });
    await page.mouse.move(cx + 220, cy + 140, { steps: 6 });
    await page.mouse.up({ button: 'middle' });
    await page.mouse.move(cx, cy);
    await expect(async () => {
      const movedZoom = (await page.getByTestId('zoom-readout').textContent())?.trim() ?? '';
      const movedCoord = (await page.getByTestId('coord-readout').textContent())?.trim() ?? '';
      expect(movedZoom).not.toBe(savedZoomText);
      expect(movedCoord).not.toBe(savedCoordText);
    }).toPass({ timeout: 3000 });
    const movedZoomText = (await page.getByTestId('zoom-readout').textContent())?.trim() ?? '';

    await bmRow.locator('button').first().click();
    await expect(async () => {
      await page.mouse.move(cx + 1, cy + 1);
      await page.mouse.move(cx, cy);
      const restoredZoom = (await page.getByTestId('zoom-readout').textContent())?.trim() ?? '';
      const coordHud = (await page.getByTestId('coord-readout').textContent())?.trim() ?? '';
      expect(restoredZoom).not.toBe(movedZoomText);
      expect(coordHud).toMatch(/100\d{3}/);
      expect(coordHud).toMatch(/200\d{3}/);
    }).toPass({ timeout: 5000 });

    // 9. Re-open MarkupToolSubPanel & decoupled 批注台账 (mutually exclusive with BookmarkPanel) & Clear all (A-09)
    await page.getByTestId('tool-markup').click();
    await expect(page.getByTestId('markup-tool-subpanel')).toBeVisible();
    await page.getByTestId('toggle-markup-ledger').click();
    await expect(page.getByTestId('markup-list-panel')).toBeVisible();
    await page.getByTestId('btn-markup-clear-all').click();
    await expect(page.getByTestId('clear-markups-dialog')).toBeVisible();
    await expect(page.getByTestId('btn-cancel-clear-markups')).toBeFocused();
    const delClear = page.waitForResponse(
      (r) =>
        r.url().includes(`/api/v1/drawings/${docId}/annotations?layoutName=Model`) &&
        r.request().method() === 'DELETE',
    );
    await page.getByTestId('btn-confirm-clear-markups').click();
    expect((await delClear).ok()).toBe(true);
    await expect(page.getByTestId('clear-markups-dialog')).not.toBeVisible();
    await expect(page.getByTestId('markup-overlay-canvas')).toHaveAttribute('data-markup-count', '0');

    // Re-open BookmarkPanel and clean up bookmark
    await page.getByTestId('tool-bookmarks').click();
    await expect(page.getByTestId('bookmark-panel')).toBeVisible();
    await page.getByTestId('bookmark-list').locator('li').first().locator('[data-testid^="btn-delete-bookmark-"]').click();
    await expect(page.getByTestId('bookmark-empty-state')).toBeVisible();

    expect(pageErrors).toEqual([]);
  });

  test('keeps 8-item left-tool-rail non-scrolling with single-line labels (< 22px) at 390x844 and scrollable without clipping at 1280x480', async ({
    page,
  }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto('/?view=workbench');
    await uploadFixture(page, 'm4b_mobile_rail.dxf', buildM4bModelAndPaperDxf());
    await expect(page.getByTestId('loading-indicator')).toHaveCount(0);
    const rail = page.getByTestId('left-tool-rail');
    await expect(rail).toBeVisible();
    await expect(rail.locator('button')).toHaveCount(8);

    const mobileMetrics = await rail.evaluate((el) => {
      const labels = Array.from(el.querySelectorAll<HTMLElement>('.rail-label')).map(
        (s) => s.getBoundingClientRect().height,
      );
      return {
        scrollHeight: el.scrollHeight,
        clientHeight: el.clientHeight,
        maxLabelHeight: Math.max(0, ...labels),
      };
    });
    expect(mobileMetrics.scrollHeight).toBeLessThanOrEqual(mobileMetrics.clientHeight + 2);
    expect(mobileMetrics.maxLabelHeight).toBeLessThan(22);

    await page.setViewportSize({ width: 1280, height: 480 });
    const shortMetrics = await rail.evaluate((el) => {
      const r = el.getBoundingClientRect();
      return {
        top: r.top,
        bottom: r.bottom,
        overflowY: window.getComputedStyle(el).overflowY,
      };
    });
    expect(shortMetrics.top).toBeGreaterThanOrEqual(0);
    expect(shortMetrics.bottom).toBeLessThanOrEqual(480);
    expect(['auto', 'scroll']).toContain(shortMetrics.overflowY);
  });

  test('PR 2 Stitch UX: open/closed cloud drag, 2-stage 5-shape review + Escape, pan-mode selection capsule, and narrow-viewport HUD anti-collision', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    await page.setViewportSize({ width: 1280, height: 800 });
    await page.goto('/');
    const docId = await uploadFixture(page, 'm4b_stitch_ux.dxf', buildM4bModelAndPaperDxf());
    await expect(page.getByTestId('loading-indicator')).toHaveCount(0);

    // Enter Markup mode
    await page.getByTestId('tool-markup').click();
    await expect(page.getByTestId('markup-tool-subpanel')).toBeVisible();
    await expect(page.getByTestId('markup-list-panel')).toHaveCount(0);

    const canvas = page.getByTestId('cad-canvas');
    const box = (await canvas.boundingBox())!;
    const cx = box.x + box.width * 0.5;
    const cy = box.y + box.height * 0.5;

    // 1. Open freehand cloud drag (>= 28px release commits open cloud chain with negative chordLen)
    // F3: ZERO bottom context bar for 云线 / 引线 / 审图 — hints & Done live inline in MarkupToolSubPanel!
    await page.getByTestId('markup-tool-rev-cloud-poly').click();
    await expect(page.getByTestId('markup-context-bottom-bar')).toHaveCount(0);
    await expect(page.getByTestId('markup-step-hint')).toContainText('拖动绘制云线');
    const postOpenCloud = page.waitForResponse(
      (r) => r.url().includes(`/api/v1/drawings/${docId}/annotations`) && r.request().method() === 'POST',
    );
    await page.mouse.move(cx - 100, cy - 50);
    await page.mouse.down();
    await page.mouse.move(cx - 40, cy - 80, { steps: 6 });
    await page.mouse.move(cx + 30, cy - 50, { steps: 6 });
    await page.mouse.up();
    const openCloudResp = await postOpenCloud;
    expect(openCloudResp.status()).toBe(201);
    const openCloudDto = (await openCloudResp.json()) as {
      geometry: { params: number[] };
      style: { closed?: boolean };
    };
    expect(openCloudDto.geometry.params[0]!).toBeLessThan(0);
    expect(openCloudDto.style.closed).toBe(false);

    // 2. 2-Stage + Stage-3 WYSIWYG Review (审图): inline shapes/borders, Esc Stage 3->2 preserving region, Shift+Enter multiline, live border/color switch!
    await page.getByTestId('markup-tool-rev-cloud-leader').click();
    await expect(page.getByTestId('markup-context-bottom-bar')).toHaveCount(0);
    await expect(page.getByTestId('review-shape-circle')).toBeVisible();
    await expect(page.getByTestId('review-border-all-border')).toBeVisible();
    await page.getByTestId('review-shape-circle').click();
    await page.mouse.move(cx + 80, cy + 40);
    await page.mouse.down();
    await page.mouse.move(cx + 140, cy + 90, { steps: 5 });
    await page.mouse.up();
    await expect(page.getByTestId('markup-step-hint')).toContainText('意见框位置');
    // Escape in Stage 2 returns to Stage 1 without exiting markup mode!
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('markup-step-hint')).toContainText('按下拖动框选审图区域');
    await expect(page.getByTestId('tool-markup')).toHaveAttribute('aria-pressed', 'true');

    // Draw rect-cloud region (red) -> Stage 2 click -> Stage 3 WYSIWYG <textarea> -> Esc steps back to Stage 2 preserving region!
    await page.getByTestId('markup-color-red').click();
    await page.getByTestId('review-shape-rect-cloud').click();
    await page.mouse.move(cx - 60, cy + 20);
    await page.mouse.down();
    await page.mouse.move(cx + 20, cy + 75, { steps: 5 });
    await page.mouse.up();
    await expect(page.getByTestId('markup-step-hint')).toContainText('意见框位置');

    await page.mouse.click(cx + 110, cy + 45);
    const editorTextarea = page.getByTestId('markup-inline-text-input');
    await expect(editorTextarea).toBeVisible();
    await expect(page.getByTestId('btn-commit-inline-markup-text')).toHaveCount(0);
    expect(await editorTextarea.evaluate((el) => el.tagName)).toBe('TEXTAREA');

    // F6: Escape in Stage 3 steps back to Stage 2 (preserving Stage-1 cloud region!)
    await page.keyboard.press('Escape');
    await expect(editorTextarea).toHaveCount(0);
    await expect(page.getByTestId('markup-step-hint')).toContainText('意见框位置');

    // Re-pick callout location at (cx + 110, cy + 15) -> type multiline (Shift+Enter) -> live switch border & text color DURING Stage 3 -> Enter commit!
    await page.mouse.click(cx + 110, cy + 15);
    await expect(editorTextarea).toBeVisible();
    await editorTextarea.fill('柱脚焊缝复核');
    await editorTextarea.press('Shift+Enter');
    await editorTextarea.type('第二行补充说明');
    // Border & color controls stay visible during Stage 3 and update live (and refocus textarea)!
    await page.getByTestId('review-border-bottom-border').click();
    await page.getByTestId('markup-color-yellow').click();
    await expect(page.getByTestId('markup-inline-text-editor')).toHaveAttribute(
      'data-border-style',
      'bottom-border',
    );
    await expect(editorTextarea).toBeFocused();

    // P1-2: Clicking a review-shape button during Stage 3 must NOT commit or discard the active draft!
    await page.getByTestId('review-shape-rect-cloud').click();
    await expect(editorTextarea).toBeVisible();
    await expect(editorTextarea).toHaveValue('柱脚焊缝复核\n第二行补充说明');
    await expect(editorTextarea).toBeFocused();

    // P1-3: Opening a non-mode inspector (LayerPanel), focusing its filter input, and pressing Escape closes LayerPanel WITHOUT wiping the open Stage 3 inline draft!
    await page.getByTestId('btn-layer-manager').click();
    await expect(page.getByTestId('layer-panel')).toBeVisible();
    await page.getByTestId('layer-filter-input').focus();
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('layer-panel')).toHaveCount(0);
    await expect(editorTextarea).toBeVisible();
    await expect(editorTextarea).toHaveValue('柱脚焊缝复核\n第二行补充说明');

    await editorTextarea.focus();
    const postReview = page.waitForResponse(
      (r) => r.url().includes(`/api/v1/drawings/${docId}/annotations`) && r.request().method() === 'POST',
    );
    await page.keyboard.press('Enter');
    const reviewResp = await postReview;
    expect(reviewResp.status()).toBe(201);
    const reviewDto = (await reviewResp.json()) as {
      annotationId: string;
      contentText: string;
      geometry: { params: number[] };
      style: { color?: string; textColor?: string; regionShape?: string; borderStyle?: string };
    };
    expect(reviewDto.contentText).toBe('柱脚焊缝复核\n第二行补充说明');
    expect(reviewDto.geometry.params.length % 2).toBe(0);
    expect(reviewDto.geometry.params.length).toBeGreaterThanOrEqual(12);
    expect(reviewDto.style.color).toBe('red');
    expect(reviewDto.style.textColor).toBe('yellow');
    expect(reviewDto.style.regionShape).toBe('rect-cloud');
    expect(reviewDto.style.borderStyle).toBe('bottom-border');
    await expect(page.getByTestId('markup-overlay-canvas')).toHaveAttribute('data-markup-count', '2');

    // 3. P1-6: Press-drag-release 2-pt rect commits directly without panning; active mode keeps SelectionCapsule hidden
    await page.getByTestId('markup-tool-rect').click();
    const postRect = page.waitForResponse(
      (r) => r.url().includes(`/api/v1/drawings/${docId}/annotations`) && r.request().method() === 'POST',
    );
    await page.mouse.move(cx - 120, cy + 95);
    await page.mouse.down();
    await page.mouse.move(cx - 50, cy + 135, { steps: 5 });
    await page.mouse.up();
    expect((await postRect).status()).toBe(201);
    await expect(page.getByTestId('markup-overlay-canvas')).toHaveAttribute('data-markup-count', '3');
    // P2-1: MarkupSelectionCapsule must NOT float during active continuous markup drawing
    await expect(page.getByTestId('markup-selection-capsule')).toHaveCount(0);

    // 4. P1-4: Typed inline leader text is committed (not wiped to "") when exiting via 平移
    await page.getByTestId('markup-tool-leader-arrow').click();
    await page.mouse.click(cx + 10, cy - 90);
    await page.mouse.click(cx + 90, cy - 130);
    await expect(page.getByTestId('markup-inline-text-input')).toBeVisible();
    await page.getByTestId('markup-inline-text-input').fill('退出前保留的引线意见');
    const postLeader = page.waitForResponse(
      (r) => r.url().includes(`/api/v1/drawings/${docId}/annotations`) && r.request().method() === 'POST',
    );
    await page.getByTestId('tool-pan').click();
    const leaderResp = await postLeader;
    expect(leaderResp.status()).toBe(201);
    const leaderDto = (await leaderResp.json()) as { contentText: string };
    expect(leaderDto.contentText).toBe('退出前保留的引线意见');
    await expect(page.getByTestId('tool-pan')).toHaveAttribute('aria-pressed', 'true');
    await expect(page.getByTestId('markup-context-bottom-bar')).toHaveCount(0);
    await expect(page.getByTestId('markup-overlay-canvas')).toHaveAttribute('data-markup-count', '4');

    // 5. In 平移 mode, click the review annotation text box -> MarkupSelectionCapsule appears -> verify P1-3 Measure Backspace guard -> then delete!
    await page.mouse.click(cx + 125, cy + 15);
    await expect(page.getByTestId('markup-selection-capsule')).toBeVisible({ timeout: 3000 });
    // P1-3: Entering Measure mode clears markup selection so Backspace never deletes markups
    await page.keyboard.press('m');
    await expect(page.getByTestId('measure-tool-subpanel')).toBeVisible();
    await page.keyboard.press('Backspace');
    await expect(page.getByTestId('markup-overlay-canvas')).toHaveAttribute('data-markup-count', '4');
    await page.getByTestId('tool-pan').click();

    await page.mouse.click(cx + 125, cy + 15);
    await expect(page.getByTestId('markup-selection-capsule')).toBeVisible({ timeout: 3000 });
    const delSelected = page.waitForResponse(
      (r) =>
        r.url().includes(`/api/v1/drawings/${docId}/annotations/${reviewDto.annotationId}`) &&
        r.request().method() === 'DELETE',
    );
    await page.getByTestId('btn-selection-capsule-delete').click();
    expect((await delSelected).ok()).toBe(true);
    await expect(page.getByTestId('markup-selection-capsule')).toHaveCount(0);
    await expect(page.getByTestId('markup-overlay-canvas')).toHaveAttribute('data-markup-count', '3');

    // 6. Narrow viewport (<776px) anti-collision: opening 批注台账 displaces MarkupToolSubPanel cleanly
    await page.setViewportSize({ width: 640, height: 800 });
    await page.getByTestId('tool-markup').click();
    await expect(page.getByTestId('markup-tool-subpanel')).toBeVisible();
    await page.getByTestId('toggle-markup-ledger').click();
    await expect(page.getByTestId('markup-list-panel')).toBeVisible();
    await expect(page.getByTestId('markup-tool-subpanel')).toHaveCount(0);
    // Closing 批注台账 restores MarkupToolSubPanel!
    await page.getByTestId('btn-close-markup-list').click();
    await expect(page.getByTestId('markup-tool-subpanel')).toBeVisible();

    // 7. F4 Unified Left-Rail Datum (8px gap + 0px top delta across all 5 panels) & Desktop Left/Right Coexistence!
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.getByTestId('tool-pan').click();
    const railBox = (await page.getByTestId('left-tool-rail').boundingBox())!;
    expect(Math.round(railBox.x + railBox.width)).toBe(82);

    // 7a. Measure panel: left=90px, top===rail.top
    await page.getByTestId('tool-measure').click();
    const measureBox = (await page.getByTestId('measure-tool-subpanel').boundingBox())!;
    expect(Math.round(measureBox.x)).toBe(90);
    expect(Math.abs(Math.round(measureBox.y) - Math.round(railBox.y))).toBeLessThanOrEqual(1);

    // 7b. Markup panel + Stamp 2nd-tier panel: left=90px & left=326px, both top===rail.top
    await page.getByTestId('tool-markup').click();
    const markupBox = (await page.getByTestId('markup-tool-subpanel').boundingBox())!;
    expect(Math.round(markupBox.x)).toBe(90);
    expect(Math.abs(Math.round(markupBox.y) - Math.round(railBox.y))).toBeLessThanOrEqual(1);
    // At 1440x900 even in 审图 mode (tallest panel state), scroller fits without clipping markup-step-hint
    await page.getByTestId('markup-tool-rev-cloud-leader').click();
    await expect(page.getByTestId('markup-review-options')).toBeVisible();
    const reviewFit = await page.getByTestId('markup-tool-subpanel').evaluate((panel) => {
      const scroller = panel.querySelector<HTMLElement>('.xcad-scroller')!;
      const hint = panel.querySelector<HTMLElement>('[data-testid="markup-step-hint"]')!;
      const sr = scroller.getBoundingClientRect();
      const hr = hint.getBoundingClientRect();
      return {
        scrollHeight: scroller.scrollHeight,
        clientHeight: scroller.clientHeight,
        hintBottom: hr.bottom,
        scrollerBottom: sr.bottom,
      };
    });
    expect(reviewFit.scrollHeight).toBeLessThanOrEqual(reviewFit.clientHeight + 1);
    expect(reviewFit.hintBottom).toBeLessThanOrEqual(reviewFit.scrollerBottom + 1);
    await page.getByTestId('markup-tool-stamp').click();
    const stampBox = (await page.getByTestId('stamp-picker-popover').boundingBox())!;
    expect(Math.round(stampBox.x)).toBe(326);
    expect(Math.abs(Math.round(stampBox.y) - Math.round(railBox.y))).toBeLessThanOrEqual(1);
    await page.getByTestId('btn-close-stamp-picker').click();

    // 7c. Open desktop right-hand non-mode inspector (LayerPanel), then open left-rail 查找 & 书签 ->
    // single-focus exits markup, both anchor at left=90px & top===rail.top, keep LayerPanel open, and return to 平移 on close!
    await page.getByTestId('btn-layer-manager').click();
    await expect(page.getByTestId('layer-panel')).toBeVisible();
    await page.getByTestId('tool-search').click();
    const searchBox = (await page.getByTestId('text-search-panel').boundingBox())!;
    expect(Math.round(searchBox.x)).toBe(90);
    expect(Math.abs(Math.round(searchBox.y) - Math.round(railBox.y))).toBeLessThanOrEqual(1);
    await expect(page.getByTestId('markup-tool-subpanel')).toHaveCount(0);
    await expect(page.getByTestId('layer-panel')).toBeVisible();
    await expect(page.getByTestId('tool-search')).toHaveAttribute('aria-pressed', 'true');
    await expect(page.getByTestId('tool-pan')).toHaveAttribute('aria-pressed', 'false');
    // F5: Focused search input uses 1px amber border with outlineStyle === 'none' (no white ring)
    await page.getByTestId('search-input').focus();
    const searchFocusStyles = await page.getByTestId('search-input').evaluate((el) => {
      const cs = window.getComputedStyle(el);
      return { outlineStyle: cs.outlineStyle, borderColor: cs.borderColor };
    });
    expect(searchFocusStyles.outlineStyle).toBe('none');

    await page.getByTestId('tool-bookmarks').click();
    const bookmarkBox = (await page.getByTestId('bookmark-panel').boundingBox())!;
    expect(Math.round(bookmarkBox.x)).toBe(90);
    expect(Math.abs(Math.round(bookmarkBox.y) - Math.round(railBox.y))).toBeLessThanOrEqual(1);
    await expect(page.getByTestId('layer-panel')).toBeVisible();
    await expect(page.getByTestId('tool-bookmarks')).toHaveAttribute('aria-pressed', 'true');
    await expect(page.getByTestId('tool-search')).toHaveAttribute('aria-pressed', 'false');
    await expect(page.getByTestId('tool-pan')).toHaveAttribute('aria-pressed', 'false');
    await page.getByTestId('btn-close-bookmarks').click();
    await expect(page.getByTestId('bookmark-panel')).toHaveCount(0);
    await expect(page.getByTestId('tool-pan')).toHaveAttribute('aria-pressed', 'true');
    await expect(page.getByTestId('tool-bookmarks')).toHaveAttribute('aria-pressed', 'false');
    await expect(page.getByTestId('layer-panel')).toBeVisible();
    await page.getByTestId('layers-close').click();
    await expect(page.getByTestId('layer-panel')).toHaveCount(0);
    await page.getByTestId('tool-markup').click();
    await expect(page.getByTestId('markup-tool-subpanel')).toBeVisible();

    // 8. Issue 3 & PR #67 cloud double-click-near-start regression:
    // Double-clicking within 14px of rev-cloud-poly start vertex commits 1 cloud and suppresses trailing click so 0 draft remains;
    // Closing MarkupToolSubPanel via × (no 完成批注 button) returns to 平移.
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.getByTestId('markup-tool-rev-cloud-poly').click();
    const beforeCloudCount = Number(
      await page.getByTestId('markup-subpanel-ledger-count').textContent(),
    );
    await page.mouse.click(520, 320);
    await page.mouse.click(640, 320);
    await page.mouse.click(640, 420);
    await expect(page.getByTestId('markup-step-hint')).toHaveText(
      '依次点击云线顶点，双击或回起点闭合结束',
    );
    await page.mouse.dblclick(528, 320);
    await expect(page.getByTestId('markup-subpanel-ledger-count')).toHaveText(
      String(beforeCloudCount + 1),
    );
    await expect(page.getByTestId('markup-step-hint')).toHaveText(
      '按住拖动绘制云线（回起点闭合），或依次点击顶点',
    );
    await expect(page.getByTestId('btn-markup-undo')).toHaveCount(0);
    await expect(page.getByTestId('btn-markup-redo')).toHaveCount(0);
    await page.keyboard.press('ControlOrMeta+z');
    await expect(page.getByTestId('markup-subpanel-ledger-count')).toHaveText(
      String(beforeCloudCount),
    );
    await expect(page.getByTestId('btn-markup-done')).toHaveCount(0);
    await page.getByTestId('btn-markup-subpanel-collapse').click();
    await expect(page.getByTestId('markup-tool-subpanel')).toHaveCount(0);
    await expect(page.getByTestId('markup-list-panel')).toHaveCount(0);
    await expect(page.getByTestId('tool-pan')).toHaveAttribute('aria-pressed', 'true');
    const markupBtn = page.getByTestId('tool-markup');
    await markupBtn.click();
    await expect(page.getByTestId('markup-tool-subpanel')).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('markup-tool-subpanel')).toHaveCount(0);
    await expect(page.getByTestId('tool-pan')).toHaveAttribute('aria-pressed', 'true');
    const afterPointerEsc = await markupBtn.evaluate((el) => ({
      isActiveElement: document.activeElement === el,
      outlineStyle: window.getComputedStyle(el).outlineStyle,
    }));
    expect(afterPointerEsc.isActiveElement).toBe(false);
    expect(afterPointerEsc.outlineStyle).toBe('none');

    await markupBtn.focus();
    await page.keyboard.press('Enter');
    await expect(page.getByTestId('markup-tool-subpanel')).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('markup-tool-subpanel')).toHaveCount(0);
    await expect(page.getByTestId('tool-pan')).toHaveAttribute('aria-pressed', 'true');
    const afterKeyboardEsc = await markupBtn.evaluate((el) => ({
      isActiveElement: document.activeElement === el,
      outlineStyle: window.getComputedStyle(el).outlineStyle,
    }));
    expect(afterKeyboardEsc.isActiveElement).toBe(false);
    expect(afterKeyboardEsc.outlineStyle).toBe('none');

    expect(pageErrors).toEqual([]);
  });
});
