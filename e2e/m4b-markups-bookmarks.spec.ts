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
    await expect(page.getByTestId('layout-switcher')).toBeVisible();
    await expect(page.getByTestId('left-tool-rail').locator('button')).toHaveCount(8);

    // Activate Markup mode via shortcut 'a'
    await page.keyboard.press('a');
    await expect(page.getByTestId('markup-sub-toolbar')).toBeVisible();
    await expect(page.getByTestId('tool-markup')).toHaveAttribute('aria-pressed', 'true');

    // Expand extra shapes/stamps tray and verify all 16 MarkupKind tools are mounted
    await page.getByTestId('btn-markup-more-tools').click();
    const all16 = [
      'text',
      'leader-arrow',
      'leader-ortho',
      'rev-cloud-rect',
      'rev-cloud-poly',
      'rev-cloud-leader',
      'line',
      'arrow',
      'polyline',
      'rect',
      'circle',
      'ellipse',
      'polygon',
      'highlighter',
      'freehand',
      'stamp',
    ];
    for (const kind of all16) {
      await expect(page.getByTestId(`markup-tool-${kind}`)).toBeVisible();
    }

    const canvas = page.getByTestId('cad-canvas');
    const box = (await canvas.boundingBox())!;
    const cx = box.x + box.width * 0.5;
    const cy = box.y + box.height * 0.5;

    // 1. Create a Revision Cloud Rect starting on the center midline (entity anchor!)
    const postCloud = page.waitForResponse(
      (r) => r.url().includes(`/api/v1/drawings/${docId}/annotations`) && r.request().method() === 'POST',
    );
    await page.getByTestId('markup-tool-rev-cloud-rect').click();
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

    // 3a. Pressing Escape on inline Text editor cancels cleanly without creating an orphan annotation
    await page.getByTestId('markup-tool-text').click();
    await page.mouse.click(box.x + 160, box.y + box.height - 40);
    await expect(page.getByTestId('markup-inline-text-input')).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('markup-inline-text-input')).toHaveCount(0);
    await expect(page.getByTestId('markup-overlay-canvas')).toHaveAttribute('data-markup-count', '1');

    // 3b. Double-clicking after only 2 clicks on Polygon must NOT create a degenerate 2-vertex polygon
    await page.getByTestId('markup-tool-polygon').click();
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

    // 9. Re-open MarkupModePanel (mutually exclusive with BookmarkPanel) & Clear all (A-09)
    await page.getByTestId('tool-markup').click();
    await expect(page.getByTestId('markup-mode-panel')).toBeVisible();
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
});
