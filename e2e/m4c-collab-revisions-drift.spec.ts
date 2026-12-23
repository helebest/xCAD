import { expect, test, type Page } from '@playwright/test';
import { buildSolidPng } from './fixtures';

/**
 * V1 fixture with:
 * - Multi-INSERT block `COL_UNIT` (entity handle `B001` inside block, inserted twice at (0,0) and (240,0))
 * - Standalone LINE `1001` at (20, 80)-(120, 80) -> MOVES by (0, +40) in V2
 * - Standalone LWPOLYLINE rect `1002` at (150, 60)-(210, 100) -> RESHAPES in V2
 * - Standalone LINE `1003` at (20, 160)-(120, 160) -> DELETED in V2
 */
function buildRevisionV1Dxf(): Buffer {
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
    '0', 'LAYER', '2', 'STRUCT', '70', '0', '62', '3', '6', 'CONTINUOUS',
    '0', 'ENDTAB',
    '0', 'ENDSEC',
    '0', 'SECTION',
    '2', 'BLOCKS',
    '0', 'BLOCK',
    '8', '0',
    '2', 'COL_UNIT',
    '70', '0',
    '10', '0.0', '20', '0.0', '30', '0.0',
    '0', 'LWPOLYLINE',
    '5', 'B001',
    '8', 'STRUCT',
    '90', '4',
    '70', '1',
    '10', '0.0', '20', '0.0',
    '10', '20.0', '20', '0.0',
    '10', '20.0', '20', '20.0',
    '10', '0.0', '20', '20.0',
    '0', 'ENDBLK',
    '0', 'ENDSEC',
    '0', 'SECTION',
    '2', 'ENTITIES',
    // Two INSERT instances of COL_UNIT sharing inner handle B001
    '0', 'INSERT', '5', 'B101', '8', 'STRUCT', '2', 'COL_UNIT', '10', '0.0', '20', '0.0', '30', '0.0',
    '0', 'INSERT', '5', 'B102', '8', 'STRUCT', '2', 'COL_UNIT', '10', '240.0', '20', '0.0', '30', '0.0',
    // 1001: MOVED in V2
    '0', 'LINE',
    '5', '1001',
    '8', 'STRUCT',
    '10', '20.0', '20', '80.0', '30', '0.0',
    '11', '120.0', '21', '80.0', '31', '0.0',
    // 1002: RESHAPED in V2
    '0', 'LWPOLYLINE',
    '5', '1002',
    '8', 'STRUCT',
    '90', '4',
    '70', '1',
    '10', '150.0', '20', '60.0',
    '10', '210.0', '20', '60.0',
    '10', '210.0', '20', '100.0',
    '10', '150.0', '20', '100.0',
    // 1003: DELETED in V2
    '0', 'LINE',
    '5', '1003',
    '8', 'STRUCT',
    '10', '20.0', '20', '160.0', '30', '0.0',
    '11', '120.0', '21', '160.0', '31', '0.0',
    // Outer frame to stabilize extents across V1/V2
    '0', 'LWPOLYLINE',
    '5', '100F',
    '8', '0',
    '90', '4',
    '70', '1',
    '10', '0.0', '20', '0.0',
    '10', '260.0', '20', '0.0',
    '10', '260.0', '20', '200.0',
    '10', '0.0', '20', '200.0',
    '0', 'ENDSEC',
    '0', 'EOF',
  ];
  return Buffer.from(`${lines.join('\n')}\n`, 'utf8');
}

function buildRevisionV2Dxf(): Buffer {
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
    '0', 'LAYER', '2', 'STRUCT', '70', '0', '62', '3', '6', 'CONTINUOUS',
    '0', 'ENDTAB',
    '0', 'ENDSEC',
    '0', 'SECTION',
    '2', 'BLOCKS',
    '0', 'BLOCK',
    '8', '0',
    '2', 'COL_UNIT',
    '70', '0',
    '10', '0.0', '20', '0.0', '30', '0.0',
    '0', 'LWPOLYLINE',
    '5', 'B001',
    '8', 'STRUCT',
    '90', '4',
    '70', '1',
    '10', '0.0', '20', '0.0',
    '10', '20.0', '20', '0.0',
    '10', '20.0', '20', '20.0',
    '10', '0.0', '20', '20.0',
    '0', 'ENDBLK',
    '0', 'ENDSEC',
    '0', 'SECTION',
    '2', 'ENTITIES',
    // Multi-INSERT: first stays at (0,0), second shifts to (240, 30)
    '0', 'INSERT', '5', 'B101', '8', 'STRUCT', '2', 'COL_UNIT', '10', '0.0', '20', '0.0', '30', '0.0',
    '0', 'INSERT', '5', 'B102', '8', 'STRUCT', '2', 'COL_UNIT', '10', '240.0', '20', '30.0', '30', '0.0',
    // 1001: MOVED cleanly by (0, +40) -> (20,120)-(120,120)
    '0', 'LINE',
    '5', '1001',
    '8', 'STRUCT',
    '10', '20.0', '20', '120.0', '30', '0.0',
    '11', '120.0', '21', '120.0', '31', '0.0',
    // 1002: RESHAPED wider & taller -> (150,60)-(240,130)
    '0', 'LWPOLYLINE',
    '5', '1002',
    '8', 'STRUCT',
    '90', '4',
    '70', '1',
    '10', '150.0', '20', '60.0',
    '10', '240.0', '20', '60.0',
    '10', '240.0', '20', '130.0',
    '10', '150.0', '20', '130.0',
    // 1003: DELETED in V2!
    // Outer frame preserved
    '0', 'LWPOLYLINE',
    '5', '100F',
    '8', '0',
    '90', '4',
    '70', '1',
    '10', '0.0', '20', '0.0',
    '10', '260.0', '20', '0.0',
    '10', '260.0', '20', '200.0',
    '10', '0.0', '20', '200.0',
    '0', 'ENDSEC',
    '0', 'EOF',
  ];
  return Buffer.from(`${lines.join('\n')}\n`, 'utf8');
}

async function uploadDrawing(page: Page, name: string, buffer: Buffer): Promise<{ docId: string; revId: string }> {
  const respPromise = page.waitForResponse(
    (resp) => resp.url().endsWith('/api/v1/drawings') && resp.request().method() === 'POST',
  );
  await page.getByTestId('file-input').setInputFiles({
    name,
    mimeType: 'application/dxf',
    buffer,
  });
  const resp = await respPromise;
  expect(resp.status()).toBe(201);
  return (await resp.json()) as { docId: string; revId: string };
}

test.describe('Phase 1-M4c: Real-Time Collab, Review Workflow, Vol=3 Snapshots, Multi-Revision & 5-State Drift E2E', () => {
  test('dual-tab auto-slot (1 & 2) live cursors, Grip drag ghost, open->resolved->closed workflow, authenticated vol=3 snapshot, 3-viewport HUD alignment & mutex, and 409 conflict recovery', async ({
    browser,
  }) => {
    // Share one BrowserContext so both tabs share localStorage leases while each tab keeps its own sessionStorage slot.
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
    const pageReviewer = await ctx.newPage();
    const pageDesigner = await ctx.newPage();
    const pageErrors: string[] = [];
    pageReviewer.on('pageerror', (e) => pageErrors.push(`reviewer: ${e.message}`));
    pageDesigner.on('pageerror', (e) => pageErrors.push(`designer: ${e.message}`));

    try {
      await pageReviewer.goto('/');
      // Tab 1 automatically claims demo slot 1 in Drawing Library with zero offline dot / zero manual identity edit
      await expect(pageReviewer.getByTestId('reviewer-avatar-initial')).toHaveText('1');
      await expect(pageReviewer.getByTestId('reviewer-connection-dot')).toHaveCount(0);

      const { docId } = await uploadDrawing(pageReviewer, 'm4c_collab_dual.dxf', buildRevisionV1Dxf());
      await expect(pageReviewer.getByTestId('loading-indicator')).toHaveCount(0);
      await expect(pageReviewer.getByTestId('left-tool-rail').locator('button')).toHaveCount(8);
      await expect(pageReviewer.getByTestId('reviewer-avatar-initial')).toHaveText('1');
      await expect(pageReviewer.getByTestId('btn-reviewer-identity')).toHaveAttribute(
        'aria-label',
        /演示用户 1/,
      );

      // Tab 2 opens the same drawing in the SAME BrowserContext -> automatically claims slot 2 ('演示用户 2') with zero manual editing
      await pageDesigner.goto(`/?docId=${encodeURIComponent(docId)}`);
      await expect(pageDesigner.getByTestId('loading-indicator')).toHaveCount(0);
      await expect(pageDesigner.getByTestId('btn-layout-switcher')).toBeVisible();
      await expect(pageDesigner.getByTestId('reviewer-avatar-initial')).toHaveText('2');
      await expect(pageDesigner.getByTestId('btn-reviewer-identity')).toHaveAttribute(
        'aria-label',
        /演示用户 2/,
      );

      // Both tabs see 2 online collaborators in the room via the read-only identity card (zero inputs/apply button)
      await pageReviewer.getByTestId('btn-reviewer-identity').click();
      await expect(pageReviewer.getByTestId('reviewer-identity-name')).toHaveText('演示用户 1');
      await expect(pageReviewer.getByTestId('reviewer-connection-badge')).toContainText('2 在线', {
        timeout: 5000,
      });
      await expect(pageReviewer.getByTestId('reviewer-identity-popover').locator('input')).toHaveCount(0);
      await pageReviewer.keyboard.press('Escape');

      await pageDesigner.getByTestId('btn-reviewer-identity').click();
      await expect(pageDesigner.getByTestId('reviewer-identity-name')).toHaveText('演示用户 2');
      await expect(pageDesigner.getByTestId('reviewer-connection-badge')).toContainText('2 在线', {
        timeout: 5000,
      });
      await pageDesigner.keyboard.press('Escape');

      // Verify single-slot mutex & exact HUD alignment (top === --xcad-topbar-offset, rightGap === 12px) across 3 viewports
      for (const vp of [
        { width: 1280, height: 800 },
        { width: 800, height: 800 },
        { width: 390, height: 844 },
      ]) {
        await pageReviewer.setViewportSize(vp);
        // Open DisplaySettingsPanel first, then open 审图身份 -> DisplaySettingsPanel closes (zero overlap)
        await pageReviewer.getByTestId('btn-display-settings').click();
        await expect(pageReviewer.getByTestId('display-settings-panel')).toBeVisible();
        await pageReviewer.getByTestId('btn-reviewer-identity').click();
        await expect(pageReviewer.getByTestId('reviewer-identity-popover')).toBeVisible();
        await expect(pageReviewer.getByTestId('display-settings-panel')).toHaveCount(0);

        await expect(async () => {
          const metrics = await pageReviewer.evaluate(() => {
            const pop = document.querySelector('[data-testid="reviewer-identity-popover"]')?.closest(
              '[data-popover-content="true"]',
            ) as HTMLElement | null;
            const topbar = document.querySelector('[data-testid="app-topbar"]') as HTMLElement | null;
            const rawOffset = getComputedStyle(document.documentElement)
              .getPropertyValue('--xcad-topbar-offset')
              .trim();
            const topbarOffset = Number.parseFloat(rawOffset);
            const rect = pop?.getBoundingClientRect();
            const topbarRect = topbar?.getBoundingClientRect();
            const vw = document.documentElement.clientWidth || window.innerWidth;
            return {
              topbarOffset,
              popTop: rect?.top ?? -1,
              popRightGap: rect ? vw - rect.right : -1,
              topbarBottom: topbarRect?.bottom ?? -1,
              popHeight: rect?.height ?? -1,
            };
          });
          expect(Math.abs(metrics.popTop - metrics.topbarOffset)).toBeLessThanOrEqual(2);
          expect(Math.abs(metrics.popRightGap - 12)).toBeLessThanOrEqual(2);
          expect(metrics.popTop).toBeGreaterThanOrEqual(metrics.topbarBottom + 10);
          expect(metrics.popHeight).toBeLessThan(120);
        }).toPass({ timeout: 3000 });

        await pageReviewer.keyboard.press('Escape');
      }
      await pageReviewer.setViewportSize({ width: 1280, height: 800 });

      const revCanvas = pageReviewer.getByTestId('cad-canvas');
      const box = (await revCanvas.boundingBox())!;
      const cx = box.x + box.width * 0.5;
      const cy = box.y + box.height * 0.5;

      // 1. Live remote cursor visibility
      await pageReviewer.mouse.move(cx - 40, cy - 20);
      await pageReviewer.mouse.move(cx + 20, cy + 10, { steps: 4 });
      await expect(pageDesigner.getByTestId('markup-overlay-canvas')).toHaveAttribute(
        'data-remote-cursor-count',
        '1',
        { timeout: 5000 },
      );

      // 2. Reviewer creates a rectangle markup -> triggers POST /annotations + async vol=3 snapshot upload & PATCH
      await pageReviewer.keyboard.press('a');
      await pageReviewer.getByTestId('markup-tool-rect').click();
      const postAnnPromise = pageReviewer.waitForResponse(
        (r) => r.url().includes(`/api/v1/drawings/${docId}/annotations`) && r.request().method() === 'POST',
      );
      const postSnapPromise = pageReviewer.waitForResponse(
        (r) => r.url().includes(`/api/v1/drawings/${docId}/snapshots`) && r.request().method() === 'POST',
      );
      const patchSnapPromise = pageReviewer.waitForResponse(
        (r) =>
          r.url().includes(`/api/v1/drawings/${docId}/annotations/`) &&
          r.request().method() === 'PATCH' &&
          String(r.request().postData() ?? '').includes('snapshotHashHex'),
      );

      await pageReviewer.mouse.click(cx - 50, cy - 30);
      await pageReviewer.mouse.move(cx + 60, cy + 40);
      await pageReviewer.mouse.click(cx + 60, cy + 40);

      const createdResp = await postAnnPromise;
      expect(createdResp.status()).toBe(201);
      const createdAnn = (await createdResp.json()) as { annotationId: string; itemRev: number };
      const snapResp = await postSnapPromise;
      expect(snapResp.status()).toBe(201);
      expect((await patchSnapPromise).ok()).toBe(true);

      // Designer sees the newly created annotation live via WebSocket
      await expect(pageDesigner.getByTestId('markup-overlay-canvas')).toHaveAttribute(
        'data-markup-count',
        '1',
        { timeout: 5000 },
      );

      // 3. Live Grip drag ghost geometry visible on Designer's canvas while Reviewer holds mouse down
      const patchGripPromise = pageReviewer.waitForResponse(
        (r) =>
          r.url().includes(`/api/v1/drawings/${docId}/annotations/${createdAnn.annotationId}`) &&
          r.request().method() === 'PATCH',
      );
      // Top-right grip of the newly drawn cloud is at (cx + 60, cy - 30)
      await pageReviewer.mouse.move(cx + 60, cy - 30);
      await pageReviewer.mouse.down();
      await pageReviewer.mouse.move(cx + 110, cy - 30, { steps: 6 });
      await expect(pageDesigner.getByTestId('markup-overlay-canvas')).toHaveAttribute(
        'data-remote-ghost-count',
        '1',
        { timeout: 5000 },
      );
      await pageReviewer.mouse.up();
      expect((await patchGripPromise).ok()).toBe(true);
      await expect(pageDesigner.getByTestId('markup-overlay-canvas')).toHaveAttribute(
        'data-remote-ghost-count',
        '0',
        { timeout: 5000 },
      );

      // 4. Designer opens MarkupListPanel (批注台账) via left-rail 批注 tool + toggle -> views authenticated vol=3 Blob snapshot, replies, and marks resolved
      if (!(await pageDesigner.getByTestId('markup-list-panel').isVisible())) {
        if (!(await pageDesigner.getByTestId('markup-tool-subpanel').isVisible())) {
          await pageDesigner.getByTestId('tool-markup').click();
        }
        await pageDesigner.getByTestId('toggle-markup-ledger').click();
      }
      await expect(pageDesigner.getByTestId('markup-list-panel')).toBeVisible();
      await pageDesigner.getByTestId(`markup-row-focus-${createdAnn.annotationId}`).click();

      const snapImg = pageDesigner.getByTestId(`markup-snapshot-img-${createdAnn.annotationId}`);
      await expect(snapImg).toBeVisible({ timeout: 5000 });
      await expect(async () => {
        const meta = await snapImg.evaluate((el) => {
          const img = el as HTMLImageElement;
          return { src: img.src, naturalWidth: img.naturalWidth, complete: img.complete };
        });
        expect(meta.src.startsWith('blob:')).toBe(true);
        expect(meta.complete).toBe(true);
        expect(meta.naturalWidth).toBeGreaterThan(0);
      }).toPass({ timeout: 5000 });

      // Designer sends reply -> status transitions to replied
      await pageDesigner.getByTestId(`markup-reply-input-${createdAnn.annotationId}`).fill('已按结构图调整梁截面');
      await pageDesigner.getByTestId(`btn-send-reply-${createdAnn.annotationId}`).click();
      await expect(pageDesigner.getByTestId(`markup-replies-${createdAnn.annotationId}`)).toContainText(
        '已按结构图调整梁截面',
      );

      // Designer clicks "标记已改" -> status becomes resolved
      await pageDesigner.getByTestId(`btn-status-resolved-${createdAnn.annotationId}`).click();
      await expect(pageDesigner.getByTestId(`markup-list-row-${createdAnn.annotationId}`)).toHaveAttribute(
        'data-status',
        'resolved',
      );

      // Reviewer opens MarkupListPanel (批注台账) -> sees live reply & resolved status -> closes & reopens
      if (!(await pageReviewer.getByTestId('markup-list-panel').isVisible())) {
        if (!(await pageReviewer.getByTestId('markup-tool-subpanel').isVisible())) {
          await pageReviewer.getByTestId('tool-markup').click();
        }
        await pageReviewer.getByTestId('toggle-markup-ledger').click();
      }
      await pageReviewer.getByTestId(`markup-row-focus-${createdAnn.annotationId}`).click();
      await expect(pageReviewer.getByTestId(`markup-replies-${createdAnn.annotationId}`)).toContainText(
        '已按结构图调整梁截面',
      );
      await pageReviewer.getByTestId(`btn-status-closed-${createdAnn.annotationId}`).click();
      await expect(pageReviewer.getByTestId(`markup-list-row-${createdAnn.annotationId}`)).toHaveAttribute(
        'data-status',
        'closed',
      );

      // Follow-up comment on a closed annotation must NOT reopen it back to 'replied'
      await expect(pageDesigner.getByTestId(`markup-list-row-${createdAnn.annotationId}`)).toHaveAttribute(
        'data-status',
        'closed',
        { timeout: 5000 },
      );
      await pageDesigner.getByTestId(`markup-reply-input-${createdAnn.annotationId}`).fill('已确认归档留存');
      await pageDesigner.getByTestId(`btn-send-reply-${createdAnn.annotationId}`).click();
      await expect(pageDesigner.getByTestId(`markup-replies-${createdAnn.annotationId}`)).toContainText(
        '已确认归档留存',
      );
      await expect(pageDesigner.getByTestId(`markup-list-row-${createdAnn.annotationId}`)).toHaveAttribute(
        'data-status',
        'closed',
      );

      // 5. Disjoint-field auto-merge on real xcad-server (severity + assignee at same baseRev)
      const latestGet = await pageReviewer.request.get(
        `/api/v1/drawings/${docId}/annotations/${createdAnn.annotationId}`,
      );
      expect(latestGet.ok()).toBe(true);
      const currentDto = (await latestGet.json()) as { itemRev: number };

      const disjointA = await pageReviewer.request.patch(
        `/api/v1/drawings/${docId}/annotations/${createdAnn.annotationId}`,
        { data: { baseRev: currentDto.itemRev, patch: { severity: 'critical' } } },
      );
      expect(disjointA.status()).toBe(200);
      const disjointB = await pageReviewer.request.patch(
        `/api/v1/drawings/${docId}/annotations/${createdAnn.annotationId}`,
        { data: { baseRev: currentDto.itemRev, patch: { assignee: '张结构' } } },
      );
      expect(disjointB.status()).toBe(200);
      const mergedDto = (await disjointB.json()) as { severity: string; assignee: string; itemRev: number };
      expect(mergedDto.severity).toBe('critical');
      expect(mergedDto.assignee).toBe('张结构');

      // 6. Same-field 409 Conflict banner & 1-click overwrite recovery against real xcad-server
      let injectedStaleOnce = false;
      await pageReviewer.route(
        `**/api/v1/drawings/${docId}/annotations/${createdAnn.annotationId}`,
        async (route) => {
          const req = route.request();
          if (req.method() === 'PATCH' && !injectedStaleOnce) {
            injectedStaleOnce = true;
            const body = req.postDataJSON() as Record<string, unknown>;
            await route.continue({
              postData: JSON.stringify({ ...body, baseRev: 1 }),
            });
            return;
          }
          await route.continue();
        },
      );

      await pageReviewer.getByTestId(`btn-status-reopened-${createdAnn.annotationId}`).click();
      await expect(pageReviewer.getByTestId('conflict-banner')).toBeVisible({ timeout: 5000 });
      await pageReviewer.getByTestId('btn-conflict-overwrite-local').click();
      await expect(pageReviewer.getByTestId('conflict-banner')).toHaveCount(0);
      await expect(pageReviewer.getByTestId(`markup-list-row-${createdAnn.annotationId}`)).toHaveAttribute(
        'data-status',
        'reopened',
      );

      expect(pageErrors).toEqual([]);
    } finally {
      await ctx.close();
    }
  });

  test('uploads V2 revision on same docId, switches V1<->V2, tracks moved/reshaped/missing_entity drift, 1-click re-snaps moved, and activates 1-click B-16 V1<->V2 diff', async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    page.on('pageerror', (e) => pageErrors.push(e.message));

    await page.setViewportSize({ width: 1280, height: 800 });
    await page.goto('/?features=compare,revisions');
    const { docId, revId: v1RevId } = await uploadDrawing(page, 'm4c_rev_plan.dxf', buildRevisionV1Dxf());
    await expect(page.getByTestId('loading-indicator')).toHaveCount(0);
    await expect(page.getByTestId('active-revision-badge')).toContainText('V1');

    // Create 3 entity-anchored annotations on V1 (matching exact handles 1001 moved, 1002 reshaped, 1003 deleted)
    // plus upload a valid vol=3 V1 snapshot for visual inspection on reshaped/missing_entity.
    const snapUpload = await page.request.post(`/api/v1/drawings/${docId}/snapshots`, {
      headers: { 'Content-Type': 'image/png' },
      data: buildSolidPng(32, 24, 220, 90, 60),
    });
    expect(snapUpload.status()).toBe(201);
    const snapDto = (await snapUpload.json()) as { snapshotHashHex: string };

    const createAnn = async (payload: Record<string, unknown>) => {
      const res = await page.request.post(`/api/v1/drawings/${docId}/annotations`, { data: payload });
      expect(res.status()).toBe(201);
      return (await res.json()) as { annotationId: string };
    };

    const movedAnn = await createAnn({
      revId: v1RevId,
      layoutName: 'Model',
      kind: 'leader-arrow',
      anchorMode: 'entity',
      entityHandleHex: '0000000000001001',
      viewportId: 0,
      entityGeomHash32: 0,
      entityBboxWcs: [20, 80, 120, 80],
      anchorWcs: [70, 80],
      geometry: { params: [5, 12, 70, 80, 90, 95] },
      style: { color: 'amber', lineWidthPx: 2, opacity: 1, fontSizePx: 14, bordered: false },
      contentText: '1001构件平移复核',
      severity: 'major',
      snapshotHashHex: snapDto.snapshotHashHex,
    });

    const reshapedAnn = await createAnn({
      revId: v1RevId,
      layoutName: 'Model',
      kind: 'rev-cloud-rect',
      anchorMode: 'entity',
      entityHandleHex: '0000000000001002',
      viewportId: 0,
      entityGeomHash32: 0,
      entityBboxWcs: [150, 60, 210, 100],
      anchorWcs: [180, 80],
      geometry: { params: [6, 145, 55, 215, 105] },
      style: { color: 'red', lineWidthPx: 2, opacity: 1, fontSizePx: 14, bordered: false },
      contentText: '1002矩形改形复核',
      severity: 'critical',
      snapshotHashHex: snapDto.snapshotHashHex,
    });

    const missingAnn = await createAnn({
      revId: v1RevId,
      layoutName: 'Model',
      kind: 'rect',
      anchorMode: 'entity',
      entityHandleHex: '0000000000001003',
      viewportId: 0,
      entityGeomHash32: 0,
      entityBboxWcs: [20, 160, 120, 160],
      anchorWcs: [70, 160],
      geometry: { params: [20, 155, 120, 165] },
      style: { color: 'violet', lineWidthPx: 2, opacity: 1, fontSizePx: 14, bordered: false },
      contentText: '1003图元已删除',
      severity: 'major',
      snapshotHashHex: snapDto.snapshotHashHex,
    });

    // Also anchor to second multi-INSERT block instance B001 at (240, 0)-(260, 20) which shifts +30 in Y in V2!
    const multiInsertAnn = await createAnn({
      revId: v1RevId,
      layoutName: 'Model',
      kind: 'rect',
      anchorMode: 'entity',
      entityHandleHex: '000000000000b001',
      viewportId: 0,
      entityGeomHash32: 0,
      entityBboxWcs: [240, 0, 260, 20],
      anchorWcs: [250, 10],
      geometry: { params: [238, -2, 262, 22] },
      style: { color: 'cyan', lineWidthPx: 2, opacity: 1, fontSizePx: 14, bordered: false },
      contentText: '多实例块柱平移复核',
      severity: 'minor',
      snapshotHashHex: snapDto.snapshotHashHex,
    });

    // Reject selecting multiple CAD files in a single revision upload while keeping V1 active
    await page.getByTestId('revision-file-input').setInputFiles([
      { name: 'dup_a.dxf', mimeType: 'application/dxf', buffer: buildRevisionV2Dxf() },
      { name: 'dup_b.dxf', mimeType: 'application/dxf', buffer: buildRevisionV2Dxf() },
    ]);
    await expect(page.getByTestId('error-banner')).toBeVisible({ timeout: 5000 });
    await expect(page.getByTestId('active-revision-badge')).toContainText('V1');
    await page.getByTestId('error-dismiss').click();

    // Upload V2 revision on the SAME docId via revision-file-input!
    const revUploadRespPromise = page.waitForResponse(
      (r) => r.url().includes(`/api/v1/drawings/${docId}/revisions`) && r.request().method() === 'POST',
    );
    await page.getByTestId('revision-file-input').setInputFiles({
      name: 'm4c_rev_plan_v2.dxf',
      mimeType: 'application/dxf',
      buffer: buildRevisionV2Dxf(),
    });
    const revUploadResp = await revUploadRespPromise;
    expect(revUploadResp.status()).toBe(201);
    const v2Detail = (await revUploadResp.json()) as { docId: string; revId: string; revNo: number };
    expect(v2Detail.docId).toBe(docId);
    expect(v2Detail.revNo).toBe(2);

    await expect(page.getByTestId('active-revision-badge')).toContainText('V2');

    // Open MarkupListPanel (批注台账) -> verify moved, reshaped, missing_entity & multi-INSERT moved drift states
    if (!(await page.getByTestId('markup-list-panel').isVisible())) {
      if (!(await page.getByTestId('markup-tool-subpanel').isVisible())) {
        await page.getByTestId('tool-markup').click();
      }
      await page.getByTestId('toggle-markup-ledger').click();
    }
    await expect(page.getByTestId('markup-list-panel')).toBeVisible();
    await expect(page.getByTestId(`markup-drift-badge-${movedAnn.annotationId}`)).toContainText('已平移');
    await expect(page.getByTestId(`markup-drift-badge-${multiInsertAnn.annotationId}`)).toContainText('已平移');
    await expect(page.getByTestId(`markup-drift-badge-${reshapedAnn.annotationId}`)).toContainText('已改形');
    await expect(page.getByTestId(`markup-drift-badge-${missingAnn.annotationId}`)).toContainText('图元已删');

    // 1-click re-snap moved annotation -> POST .../reanchor succeeds, createdRevId stays V1, anchoredRevId -> V2
    const reanchorPromise = page.waitForResponse(
      (r) =>
        r.url().includes(`/api/v1/drawings/${docId}/annotations/${movedAnn.annotationId}/reanchor`) &&
        r.request().method() === 'POST',
    );
    await page.getByTestId(`btn-reanchor-${movedAnn.annotationId}`).click();
    const reanchorResp = await reanchorPromise;
    expect(reanchorResp.status()).toBe(200);
    const reanchoredDto = (await reanchorResp.json()) as {
      createdRevId: string;
      anchoredRevId: string;
      anchorWcs: [number, number];
    };
    expect(reanchoredDto.createdRevId).toBe(v1RevId);
    expect(reanchoredDto.anchoredRevId).toBe(v2Detail.revId);
    expect(Math.abs(reanchoredDto.anchorWcs[1] - 120)).toBeLessThan(1e-3);
    await expect(page.getByTestId(`markup-drift-badge-${movedAnn.annotationId}`)).toContainText('正常');

    // Inspect V1 snapshot on reshaped annotation
    await page.getByTestId(`btn-inspect-v1-snapshot-${reshapedAnn.annotationId}`).click();
    await expect(page.getByTestId(`markup-snapshot-img-${reshapedAnn.annotationId}`)).toBeVisible();

    // Open RevisionHistoryPopover -> switch to V1, verify V1 badge, switch back to V2
    await page.getByTestId('btn-revision-history').click();
    await expect(page.getByTestId('revision-history-popover')).toBeVisible();
    await page.getByTestId('revision-item-v1').click();
    await expect(page.getByTestId('active-revision-badge')).toContainText('V1');

    await page.getByTestId('btn-revision-history').click();
    await page.getByTestId('revision-item-v2').click();
    await expect(page.getByTestId('active-revision-badge')).toContainText('V2');

    // 1-click "与 V1 对比 (B-16)" from RevisionHistoryPopover -> activates same-docId V1<->V2 diff!
    await page.getByTestId('btn-revision-history').click();
    await page.getByTestId('btn-compare-prev-revision').click();
    await expect(page.getByTestId('compare-overlay-panel')).toBeVisible({ timeout: 5000 });
    await expect(page.getByTestId('compare-sub-toolbar')).toBeVisible({ timeout: 5000 });

    expect(pageErrors).toEqual([]);
  });
});
