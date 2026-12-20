import {
  MARKUP_REVIEW_REGION_SHAPES,
  MARKUP_SEMANTIC_COLORS,
  MARKUP_STROKE_WIDTHS,
  MARKUP_TEXT_BORDER_STYLES,
  MarkupSessionManager,
  STAMP_PRESETS,
  XCadClient,
  buildMarkupParams,
  createLocalAnnotation,
  type CadCamera,
} from '@xcad/sdk';
import { flushPromises, mount } from '@vue/test-utils';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { nextTick } from 'vue';
import App from './App.vue';
import MarkupContextBottomBar from './components/MarkupContextBottomBar.vue';
import MarkupListPanel from './components/MarkupListPanel.vue';
import MarkupSelectionCapsule from './components/MarkupSelectionCapsule.vue';
import MarkupToolSubPanel from './components/MarkupToolSubPanel.vue';
import StampPickerPopover from './components/StampPickerPopover.vue';
import {
  computeMarkupTextBoxWcs,
  drawMarkupOverlay,
  readCanvasSansFont,
  resolveMarkupColor,
} from './markup-overlay';
import { SnapshotBlobLruCache } from './snapshot-blob-cache';
import { handleStubDrawingFetch, openStubDrawingInApp } from './test-workbench-stub';

function createStubClient(role: 'admin' | 'reviewer' | 'designer' | 'viewer' = 'reviewer'): XCadClient {
  return new XCadClient({
    baseUrl: 'http://127.0.0.1:8090',
    fetchImpl: async (input, init) => {
      const stubRes = handleStubDrawingFetch(input, init);
      if (stubRes) return stubRes;
      const url = String(input);
      if (url.endsWith('/api/v1/health')) {
        return new Response(
          JSON.stringify({ status: 'ok', engine: 'xcad', xcfVersion: 1 }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
      if (url.endsWith('/api/v1/session')) {
        return new Response(
          JSON.stringify({
            authMode: 'open',
            userSub: 'u-markup-test',
            userName: '张工',
            userRole: role,
            watermarkEnforced: false,
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
      if (url.includes('/annotations')) {
        return new Response(JSON.stringify([]), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      if (url.includes('/bookmarks')) {
        return new Response(JSON.stringify([]), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      return new Response(JSON.stringify([]), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      });
    },
  });
}

describe('PR 2 — Stitch Markup UX Renovation (Sub-Panel, 2-Stage Review, Selection Capsule & Streamlined Ledger)', () => {
  beforeEach(() => {
    localStorage.clear();
  });

  it('renders 228px left MarkupToolSubPanel with 8 colors, 4 widths, exact Stitch 3x4 12-item order, folded extra tools, and default-closed ledger switch', async () => {
    const wrapper = mount(MarkupToolSubPanel, {
      props: {
        open: true,
        activeKind: 'rev-cloud-poly',
        activeColor: 'red',
        activeLineWidth: 2,
        markupsVisible: true,
        ledgerOpen: false,
        itemCount: 3,
        canUndo: true,
        canRedo: false,
        reviewerRole: 'reviewer',
        stampPickerOpen: false,
        stampPreset: 'urgent',
        stampCustomTitle: '审图复核',
        stampCustomAuthor: '张工',
        stampCustomDate: '2026-12-20',
      },
    });

    const aside = wrapper.get('[data-testid="markup-tool-subpanel"]');
    expect(aside.classes()).toContain('w-[228px]');
    expect(aside.classes()).toContain('left-[84px]');

    // 8 semantic colors & 4 stroke widths
    expect(MARKUP_SEMANTIC_COLORS).toHaveLength(8);
    for (const c of MARKUP_SEMANTIC_COLORS) {
      expect(wrapper.find(`[data-testid="markup-color-${c}"]`).exists()).toBe(true);
    }
    for (const w of MARKUP_STROKE_WIDTHS) {
      expect(wrapper.find(`[data-testid="markup-width-${w}"]`).exists()).toBe(true);
    }
    await wrapper.get('[data-testid="markup-color-yellow"]').trigger('click');
    expect(wrapper.emitted('update:activeColor')?.[0]).toEqual(['yellow']);
    await wrapper.get('[data-testid="markup-color-contrast"]').trigger('click');
    expect(wrapper.emitted('update:activeColor')?.[1]).toEqual(['contrast']);
    await wrapper.get('[data-testid="markup-width-5"]').trigger('click');
    expect(wrapper.emitted('update:activeLineWidth')?.[0]).toEqual([5]);

    // Exact Stitch 3x4 12-item order with NO 更多图形 drawer
    expect(wrapper.find('[data-testid="btn-markup-more-tools"]').exists()).toBe(false);
    const gridButtons = wrapper
      .get('[role="radiogroup"][aria-label="批注类型选择"]')
      .findAll('button');
    expect(gridButtons.map((b) => b.attributes('data-testid'))).toEqual([
      'markup-tool-freehand',
      'markup-tool-arrow',
      'markup-tool-text',
      'markup-tool-rev-cloud-poly',
      'markup-tool-photo-pin',
      'markup-tool-leader-arrow',
      'markup-tool-line',
      'markup-tool-rect',
      'markup-tool-ellipse',
      'markup-tool-rev-cloud-leader',
      'markup-tool-stamp',
      'btn-markup-toggle-visible',
    ]);
    expect(gridButtons[11]!.text()).toContain('隐藏');

    // Toggle Hide/Show label flips to 显示 when markupsVisible === false
    await wrapper.setProps({ markupsVisible: false });
    expect(wrapper.get('[data-testid="btn-markup-toggle-visible"]').text()).toContain('显示');

    // Bottom ledger switch shows count badge and emits update:ledgerOpen
    expect(wrapper.get('[data-testid="markup-subpanel-ledger-count"]').text()).toBe('3');
    await wrapper.get('[data-testid="toggle-markup-ledger"]').setValue(true);
    expect(wrapper.emitted('update:ledgerOpen')?.[0]).toEqual([true]);

    // Collapse emits collapse cleanly without closing mode
    await wrapper.get('[data-testid="btn-markup-subpanel-collapse"]').trigger('click');
    expect(wrapper.emitted('collapse')).toHaveLength(1);

    wrapper.unmount();
  });

  it('renders MarkupContextBottomBar across cloud, leader, review Stage 1 (5 shapes), and review Stage 2 (3 borders) with ZERO duplicate color/width controls', async () => {
    const wrapper = mount(MarkupContextBottomBar, {
      props: {
        open: true,
        mode: 'cloud',
        regionShape: 'rect-cloud',
        borderStyle: 'all-border',
      },
    });

    expect(wrapper.get('[data-testid="markup-context-prompt"]').text()).toBe('按下拖动绘制云线');
    expect(wrapper.find('[data-testid^="markup-ctx-color-"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid^="markup-ctx-text-color-"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid^="markup-ctx-width-"]').exists()).toBe(false);

    // Leader mode prompt switches on leaderHasStart with zero duplicate controls
    await wrapper.setProps({ mode: 'leader', leaderHasStart: false });
    expect(wrapper.get('[data-testid="markup-context-prompt"]').text()).toBe('点击确定引线起点');
    await wrapper.setProps({ leaderHasStart: true });
    expect(wrapper.get('[data-testid="markup-context-prompt"]').text()).toBe('点击确定文本框位置');
    expect(wrapper.find('[data-testid^="markup-ctx-color-"]').exists()).toBe(false);

    // Stage 1: 5 region shapes, zero duplicate swatches/widths
    await wrapper.setProps({ mode: 'review-stage-1' });
    expect(wrapper.get('[data-testid="markup-context-prompt"]').text()).toBe('按下拖动绘制矩形云线');
    for (const s of MARKUP_REVIEW_REGION_SHAPES) {
      expect(wrapper.find(`[data-testid="review-shape-${s}"]`).exists()).toBe(true);
    }
    expect(wrapper.find('[data-testid^="markup-ctx-color-"]').exists()).toBe(false);
    await wrapper.get('[data-testid="review-shape-ellipse"]').trigger('click');
    expect(wrapper.emitted('update:regionShape')?.[0]).toEqual(['ellipse']);

    // Stage 2: 3 border styles, zero duplicate text color swatches
    await wrapper.setProps({ mode: 'review-stage-2' });
    expect(wrapper.get('[data-testid="markup-context-prompt"]').text()).toBe('点击确定文本框位置');
    for (const b of MARKUP_TEXT_BORDER_STYLES) {
      expect(wrapper.find(`[data-testid="review-border-${b}"]`).exists()).toBe(true);
    }
    expect(wrapper.find('[data-testid^="markup-ctx-text-color-"]').exists()).toBe(false);
    await wrapper.get('[data-testid="review-border-bottom-border"]').trigger('click');
    expect(wrapper.emitted('update:borderStyle')?.[0]).toEqual(['bottom-border']);

    // Done button emits done
    await wrapper.get('[data-testid="btn-markup-context-done"]').trigger('click');
    expect(wrapper.emitted('done')).toHaveLength(1);
    wrapper.unmount();
  });

  it('renders 3x2 6-stamp SVG picker cards and role-gated MarkupSelectionCapsule actions', async () => {
    const stampWrapper = mount(StampPickerPopover, {
      props: {
        open: true,
        selectedPreset: 'urgent',
        customTitle: '自定义章',
        customAuthor: '张工',
        customDate: '2026-12-20',
      },
    });
    expect(STAMP_PRESETS.map((p) => p.label)).toEqual(['已审', '合格', '修改', '作废', '会签', '旗帜']);
    // Short-viewport scrollability constraints on StampPickerPopover
    const stampAside = stampWrapper.get('[data-testid="stamp-picker-popover"]');
    expect(stampAside.attributes('class')).toContain(
      'max-h-[calc(100dvh-var(--xcad-topbar-offset,60px)-24px)]',
    );
    expect(stampAside.find('.overflow-y-auto').exists()).toBe(true);
    for (const preset of STAMP_PRESETS) {
      const btn = stampWrapper.get(`[data-testid="stamp-preset-${preset.id}"]`);
      expect(btn.find('svg').exists()).toBe(true);
      expect(btn.text()).toContain(preset.label);
    }
    await stampWrapper.get('[data-testid="stamp-preset-approved"]').trigger('click');
    expect(stampWrapper.emitted('update:selectedPreset')?.[0]).toEqual(['approved']);
    expect(stampWrapper.emitted('close')).toHaveLength(1);
    stampWrapper.unmount();

    const photoItem = createLocalAnnotation({
      annotationId: 'ann-photo-1',
      docId: 'doc-1',
      layoutName: 'Model',
      kind: 'photo-pin',
      params: [10, 20, 4],
      attachments: [{ imageUrl: 'data:image/png;base64,AA==', caption: '现场' }],
    });
    const capsule = mount(MarkupSelectionCapsule, {
      props: {
        open: true,
        item: photoItem,
        leftPx: 300,
        topPx: 180,
        canDelete: true,
      },
    });
    expect(capsule.get('[data-testid="selection-capsule-label"]').text()).toBe('图片');
    expect(capsule.get('[data-testid="btn-selection-capsule-detail"]').text()).toContain('查看照片');
    await capsule.get('[data-testid="btn-selection-capsule-detail"]').trigger('click');
    expect(capsule.emitted('detail')?.[0]).toEqual([photoItem]);
    await capsule.get('[data-testid="btn-selection-capsule-delete"]').trigger('click');
    expect(capsule.emitted('delete')?.[0]).toEqual(['ann-photo-1']);

    await capsule.setProps({ canDelete: false });
    expect(capsule.find('[data-testid="btn-selection-capsule-delete"]').exists()).toBe(false);
    capsule.unmount();
  });

  it('supports streamlined 批注台账 with per-row role-gated delete, foldable advanced filters, and solid cloud + contrast overlay rendering', async () => {
    const client = createStubClient('designer');
    const cache = new SnapshotBlobLruCache(4);
    const ownItem = createLocalAnnotation({
      annotationId: 'ann-own',
      docId: 'doc-1',
      layoutName: 'Model',
      kind: 'rev-cloud-leader',
      params: buildMarkupParams(
        'rev-cloud-leader',
        [
          [0, 0],
          [20, 16],
        ],
        {
          worldUnitScale: 1,
          chordLen: 4,
          regionShape: 'rect-cloud',
          borderStyle: 'all-border',
          textBoxWcs: [30, 4, 46, 12],
        },
      ),
      style: { color: 'yellow', textColor: 'contrast', lineWidthPx: 3, borderStyle: 'all-border' },
      contentText: '核对柱截面',
      authorSub: 'u-designer',
    });
    const otherItem = createLocalAnnotation({
      annotationId: 'ann-other',
      docId: 'doc-1',
      layoutName: 'Model',
      kind: 'rect',
      params: [0, 0, 10, 10],
      contentText: '他人批注',
      authorSub: 'u-reviewer',
    });

    const listWrapper = mount(MarkupListPanel, {
      props: {
        open: true,
        items: [ownItem, otherItem],
        selectedId: null,
        reviewerRole: 'designer',
        reviewerSub: 'u-designer',
        client,
        snapshotCache: cache,
        activeDocId: 'doc-1',
        activeRevNo: 1,
      },
    });

    expect(listWrapper.get('#markup-list-panel-title').text()).toBe('批注台账');
    expect(listWrapper.get('[data-testid="markup-list-count"]').text()).toBe('2');
    // Advanced filter drawer starts hidden (collapsed) by default, and toggles open on click
    const advFilters = listWrapper.get('[data-testid="markup-advanced-filters"]');
    expect(advFilters.attributes('data-expanded')).toBe('false');
    expect((advFilters.element as HTMLElement).style.display).toBe('none');
    await listWrapper.get('[data-testid="btn-markup-toggle-filters"]').trigger('click');
    expect(advFilters.attributes('data-expanded')).toBe('true');
    expect((advFilters.element as HTMLElement).style.display).not.toBe('none');
    // Designer sees delete icon ONLY on own annotation
    expect(listWrapper.find('[data-testid="btn-delete-markup-ann-own"]').exists()).toBe(true);
    expect(listWrapper.find('[data-testid="btn-delete-markup-ann-other"]').exists()).toBe(false);
    await listWrapper.get('[data-testid="btn-delete-markup-ann-own"]').trigger('click');
    expect(listWrapper.emitted('deleteItem')?.[0]).toEqual(['ann-own']);
    listWrapper.unmount();
    cache.dispose();
    client.dispose();

    // Dynamic WCS text box & polarity-inverting contrast color on print/light paper
    expect(resolveMarkupColor('contrast', true)).toBe('black');
    const tbSmall = computeMarkupTextBoxWcs('柱截面复核', [100, 100], 0.5, 36);
    expect(tbSmall[2] - tbSmall[0]).toBeGreaterThan(20);
    expect(tbSmall[3] - tbSmall[1]).toBeGreaterThan(10);

    // Solid opaque cloud draft preview (no dashed line during open cloud drag)
    const setLineDashSpy = vi.fn();
    const mockCtx = {
      setTransform: vi.fn(),
      scale: vi.fn(),
      translate: vi.fn(),
      clearRect: vi.fn(),
      save: vi.fn(),
      restore: vi.fn(),
      beginPath: vi.fn(),
      moveTo: vi.fn(),
      lineTo: vi.fn(),
      closePath: vi.fn(),
      stroke: vi.fn(),
      fill: vi.fn(),
      clip: vi.fn(),
      rect: vi.fn(),
      fillRect: vi.fn(),
      strokeRect: vi.fn(),
      fillText: vi.fn(),
      setLineDash: setLineDashSpy,
      measureText: vi.fn(() => ({ width: 42 })),
      strokeStyle: '',
      fillStyle: '',
      lineWidth: 1,
      lineCap: 'round',
      lineJoin: 'round',
      globalAlpha: 1,
      font: '',
      textAlign: 'left',
      textBaseline: 'middle',
    };
    const mockCanvas = {
      width: 0,
      height: 0,
      getContext: () => mockCtx,
    } as unknown as HTMLCanvasElement;
    const mockCamera = {
      viewportWidth: 800,
      viewportHeight: 600,
      scale: 1,
      worldToScreen: (x: number, y: number): [number, number] => [x + 400, 300 - y],
    };
    const mgr = new MarkupSessionManager();
    await mgr.ensureReady();
    try {
      drawMarkupOverlay(
        mockCanvas,
        mockCamera as never,
        mgr,
        [ownItem],
        null,
        true,
        {
          kind: 'rev-cloud-poly',
          params: [],
          style: { color: 'yellow', lineWidthPx: 3, opacity: 1, fontSizePx: 14, bordered: false },
          contentText: '',
          solidPreview: true,
          openCloudDraft: {
            chordLen: 28,
            points: [
              [0, 0],
              [30, 20],
              [60, 0],
            ],
          },
        },
      );
      expect(setLineDashSpy).not.toHaveBeenCalled();
    } finally {
      mgr.dispose();
    }
  });

  it('enforces default-closed ledger with session memory, collapse-without-exit, narrow-viewport displacement, and 4 exit paths back to 平移 in App.vue', async () => {
    const client = createStubClient('reviewer');
    const wrapper = mount(App, {
      props: { client, initialView: 'workbench' },
      attachTo: document.body,
    });
    await flushPromises();
    await openStubDrawingInApp(wrapper);

    // 1. Entering Markup opens left MarkupToolSubPanel with right ledger DEFAULT CLOSED
    await wrapper.get('[data-testid="tool-markup"]').trigger('click');
    await nextTick();
    expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="markup-list-panel"]').exists()).toBe(false);
    // Default tool is rev-cloud-poly -> bottom context bar is open
    expect(wrapper.find('[data-testid="markup-context-bottom-bar"]').exists()).toBe(true);

    // 2. Collapse sub-panel via X keeps continuous markup active + bottom context bar alive
    await wrapper.get('[data-testid="btn-markup-subpanel-collapse"]').trigger('click');
    await nextTick();
    expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(false);
    expect(wrapper.get('[data-testid="tool-markup"]').attributes('aria-pressed')).toBe('true');
    expect(wrapper.find('[data-testid="markup-context-bottom-bar"]').exists()).toBe(true);

    // Clicking active 批注 rail button re-expands sub-panel
    await wrapper.get('[data-testid="tool-markup"]').trigger('click');
    await nextTick();
    expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(true);

    // 3. Toggle ledger ON -> remembered across mode exit & re-entry
    await wrapper.get('[data-testid="toggle-markup-ledger"]').setValue(true);
    await nextTick();
    expect(wrapper.find('[data-testid="markup-list-panel"]').exists()).toBe(true);

    // Exit Path 2: bottom bar ✓ exits cleanly back to 平移
    await wrapper.get('[data-testid="btn-markup-context-done"]').trigger('click');
    await nextTick();
    expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="markup-list-panel"]').exists()).toBe(false);
    expect(wrapper.get('[data-testid="tool-pan"]').attributes('aria-pressed')).toBe('true');

    // Re-enter Markup -> remembers ledger preference (open on desktop)
    await wrapper.get('[data-testid="tool-markup"]').trigger('click');
    await nextTick();
    expect(wrapper.find('[data-testid="markup-list-panel"]').exists()).toBe(true);

      // Exit Path 1: click 平移 rail button exits back to 平移 & clears rail focus
      await wrapper.get('[data-testid="tool-pan"]').trigger('click');
      await nextTick();
      expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(false);
      expect(wrapper.get('[data-testid="tool-pan"]').attributes('aria-pressed')).toBe('true');

      // Issue 3: Keyboard-focused 批注 rail button -> Escape exits back to 平移 & blurs rail focus
      const markupBtn = wrapper.get('[data-testid="tool-markup"]').element as HTMLButtonElement;
      markupBtn.focus();
      markupBtn.dispatchEvent(new MouseEvent('click', { bubbles: true, detail: 0 }));
      await nextTick();
      expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(true);
      expect(document.activeElement).toBe(markupBtn);
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
      await nextTick();
      expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(false);
      expect(wrapper.get('[data-testid="tool-pan"]').attributes('aria-pressed')).toBe('true');
      expect(document.activeElement).not.toBe(markupBtn);

      // Keyboard activation (detail === 0) on tool-pan while exiting 批注 keeps focus on tool-pan
      await wrapper.get('[data-testid="tool-markup"]').trigger('click');
      await nextTick();
      expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(true);
      const panBtn = wrapper.get('[data-testid="tool-pan"]').element as HTMLButtonElement;
      panBtn.focus();
      panBtn.dispatchEvent(new MouseEvent('click', { bubbles: true, detail: 0 }));
      await nextTick();
      expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(false);
      expect(wrapper.get('[data-testid="tool-pan"]').attributes('aria-pressed')).toBe('true');
      expect(document.activeElement).toBe(panBtn);

    // Exit Path 4: right-click on idle canvas exits back to 平移
    await wrapper.get('[data-testid="tool-markup"]').trigger('click');
    await nextTick();
    expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(true);
    await wrapper.get('canvas[data-testid="cad-canvas"]').trigger('contextmenu');
    await nextTick();
    expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(false);
    expect(wrapper.get('[data-testid="tool-pan"]').attributes('aria-pressed')).toBe('true');

    // Narrow viewport (< 776px): opening LayerPanel hides MarkupToolSubPanel; clicking 批注 closes LayerPanel and restores sub-panel
    const origInnerWidth = window.innerWidth;
    try {
      Object.defineProperty(window, 'innerWidth', { configurable: true, value: 640 });
      window.dispatchEvent(new Event('resize'));
      await nextTick();

      await wrapper.get('[data-testid="tool-markup"]').trigger('click');
      await nextTick();
      expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(true);
      // Ledger does not auto-open on narrow mobile to protect canvas
      expect(wrapper.find('[data-testid="markup-list-panel"]').exists()).toBe(false);

      await wrapper.get('[data-testid="btn-layer-manager"]').trigger('click');
      await nextTick();
      expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(false);

      await wrapper.get('[data-testid="tool-markup"]').trigger('click');
      await nextTick();
      expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(true);
      // P1-7: narrow-viewport clearance reserves 220px/228px when context bottom bar is open
      expect(wrapper.get('[data-testid="markup-tool-subpanel"]').attributes('class')).toContain(
        'max-[640px]:max-h-[calc(100dvh-var(--xcad-topbar-offset,148px)-220px)]',
      );
      expect(wrapper.get('[data-testid="markup-tool-subpanel"]').attributes('class')).toContain(
        'max-[640px]:top-[var(--xcad-topbar-offset,60px)]',
      );
    } finally {
      Object.defineProperty(window, 'innerWidth', { configurable: true, value: origInnerWidth });
      window.dispatchEvent(new Event('resize'));
    }

    wrapper.unmount();
    client.dispose();
  });

  it('P1-5 zoom-out box fidelity: v2 rev-cloud-leader strokeRect never widens past WCS tb[0..3]', async () => {
    const mgr = new MarkupSessionManager();
    await mgr.ensureReady();
    try {
      const reviewParams = buildMarkupParams(
        'rev-cloud-leader',
        [
          [0, 0],
          [20, 16],
        ],
        {
          worldUnitScale: 1,
          chordLen: 4,
          regionShape: 'rect-cloud',
          borderStyle: 'all-border',
          textBoxWcs: [30, 4, 60, 16],
        },
      );
      const ann = createLocalAnnotation({
        annotationId: 'ann-zoomout-review',
        docId: 'doc-z',
        layoutName: 'Model',
        kind: 'rev-cloud-leader',
        params: reviewParams,
        contentText: '超长审图意见缩放边界不溢出测试',
        style: {
          color: 'red',
          lineWidthPx: 2,
          fontSizePx: 14,
          worldTextHeight: 14,
          regionShape: 'rect-cloud',
          borderStyle: 'all-border',
          textColor: 'contrast',
        },
      });
      mgr.upsert(ann, false);

      const strokeRects: Array<[number, number, number, number]> = [];
      const mockCtx = {
        save: vi.fn(),
        restore: vi.fn(),
        clearRect: vi.fn(),
        beginPath: vi.fn(),
        moveTo: vi.fn(),
        lineTo: vi.fn(),
        closePath: vi.fn(),
        arc: vi.fn(),
        rect: vi.fn(),
        clip: vi.fn(),
        stroke: vi.fn(),
        fill: vi.fn(),
        fillRect: vi.fn(),
        strokeRect: vi.fn((x: number, y: number, w: number, h: number) => {
          strokeRects.push([x, y, w, h]);
        }),
        fillText: vi.fn(),
        measureText: vi.fn((s: string) => ({ width: s.length * 14 })),
        setLineDash: vi.fn(),
        setTransform: vi.fn(),
        scale: vi.fn(),
      } as unknown as CanvasRenderingContext2D;
      const canvas = {
        width: 800,
        height: 600,
        getContext: () => mockCtx,
      } as unknown as HTMLCanvasElement;
      // Zoomed far out: scale = 0.5 -> WCS [30..60] x [4..16] projects to exactly 15px x 6px!
      const cam = {
        viewportWidth: 800,
        viewportHeight: 600,
        scale: 0.5,
        worldToScreen: (wx: number, wy: number): [number, number] => [100 + wx * 0.5, 300 - wy * 0.5],
      } as unknown as CadCamera;

      drawMarkupOverlay(canvas, cam, mgr, [ann], null, true, null);

      expect(strokeRects.length).toBe(1);
      const [rx, ry, rw, rh] = strokeRects[0]!;
      expect(rx).toBeCloseTo(115, 5);
      expect(ry).toBeCloseTo(292, 5);
      expect(rw).toBeCloseTo(15, 5);
      expect(rh).toBeCloseTo(6, 5);

      // readCanvasSansFont respects default 10px floor while allowing fitToBox minPx=5
      expect(readCanvasSansFont(500, 7)).toContain('10px');
      expect(readCanvasSansFont(500, 7, 5)).toContain('7px');

      // 4-corner rotated projection at 45 deg never collapses box height to 2px
      strokeRects.length = 0;
      const cos45 = Math.SQRT1_2;
      const sin45 = Math.SQRT1_2;
      const rotCam = {
        viewportWidth: 800,
        viewportHeight: 600,
        scale: 2,
        worldToScreen: (wx: number, wy: number): [number, number] => [
          400 + (wx * cos45 - wy * sin45) * 2,
          300 - (wx * sin45 + wy * cos45) * 2,
        ],
      } as unknown as CadCamera;
      drawMarkupOverlay(canvas, rotCam, mgr, [ann], null, true, null);
      expect(strokeRects.length).toBe(1);
      expect(strokeRects[0]![2]).toBeGreaterThan(40);
      expect(strokeRects[0]![3]).toBeGreaterThan(40);
    } finally {
      mgr.dispose();
    }
  });

  it('P1-9 Delete -> Ctrl+Z Undo -> resync clears old tombstones and preserves restored annotation', async () => {
    const initialAnn = createLocalAnnotation({
      annotationId: 'ann-s1',
      docId: 'doc-undo-resync',
      layoutName: 'Model',
      kind: 'rect',
      params: [10, 10, 40, 30],
      contentText: '待恢复批注',
      authorSub: 'user-rev',
    });
    const serverAnns = new Map<string, ReturnType<typeof createLocalAnnotation>>([
      ['ann-s1', initialAnn],
    ]);
    let createdCount = 0;

    const stubClient = {
      isDisposed: () => false,
      dispose: () => {},
      getSession: vi.fn(async () => ({
        authMode: 'open' as const,
        userSub: 'user-rev',
        userName: '审图员',
        userRole: 'reviewer' as const,
        watermarkEnforced: false,
      })),
      listDrawings: vi.fn(async () => []),
      getDrawing: vi.fn(async () => ({
        docId: 'doc-undo-resync',
        revId: 'rev-1',
        revNo: 1,
        filename: 'undo_test.dxf',
        uploadedAtMs: 1,
        layouts: [
          {
            layoutId: 'lay-0',
            layoutIndex: 0,
            name: 'Model',
            isPaper: false,
            primCount: 1,
            xcfRawLen: 64,
            xcfStoredLen: 64,
            etag: 'e1',
            xcfUrl: '/api/v1/drawings/doc-undo-resync/layouts/lay-0/xcf',
          },
        ],
      })),
      listRevisions: vi.fn(async () => []),
      fetchLayoutXcf: vi.fn(async () => new ArrayBuffer(32)),
      listAnnotations: vi.fn(async () => Array.from(serverAnns.values())),
      listBookmarks: vi.fn(async () => []),
      deleteAnnotation: vi.fn(async (_docId: string, annId: string) => {
        if (annId === 'ann-s2') {
          throw new Error('simulated delete failure');
        }
        serverAnns.delete(annId);
      }),
      createAnnotation: vi.fn(async (_docId: string, payload: Record<string, unknown>) => {
        createdCount += 1;
        const newId = `ann-s${createdCount + 1}`;
        const saved = createLocalAnnotation({
          annotationId: newId,
          docId: 'doc-undo-resync',
          layoutName: String(payload.layoutName ?? 'Model'),
          kind: (payload.kind as 'rect') ?? 'rect',
          params: ((payload.geometry as { params: number[] } | undefined)?.params ?? [10, 10, 40, 30]),
          contentText: String(payload.contentText ?? ''),
          authorSub: 'user-rev',
        });
        serverAnns.set(newId, saved);
        return saved;
      }),
      fetchSnapshotBlob: vi.fn(async () => new Blob([new Uint8Array([0x89, 0x50])], { type: 'image/png' })),
    } as unknown as XCadClient;

    window.history.replaceState({}, '', '/?docId=doc-undo-resync');
    const wrapper = mount(App, { props: { client: stubClient }, attachTo: document.body });
    try {
      await flushPromises();
      await wrapper.get('[data-testid="tool-markup"]').trigger('click');
      await flushPromises();
      await wrapper.get('[data-testid="toggle-markup-ledger"]').setValue(true);
      await flushPromises();
      expect(wrapper.find('[data-testid="markup-list-row-ann-s1"]').exists()).toBe(true);

      // 1. Delete ann-s1 via per-row delete button
      await wrapper.get('[data-testid="btn-delete-markup-ann-s1"]').trigger('click');
      await flushPromises();
      expect(wrapper.find('[data-testid="markup-list-row-ann-s1"]').exists()).toBe(false);

      // 2. Undo deletion via btn-markup-undo -> re-creates ann-s2 and MUST NOT tombstone ann-s2!
      await wrapper.get('[data-testid="btn-markup-undo"]').trigger('click');
      await flushPromises();
      expect(createdCount).toBe(1);
      expect(wrapper.find('[data-testid="markup-list-row-ann-s2"]').exists()).toBe(true);

      // 3. Simulated DELETE failure on ann-s2 clears tombstone before resync so server's ann-s2 is restored
      await wrapper.get('[data-testid="btn-delete-markup-ann-s2"]').trigger('click');
      await flushPromises();
      expect(wrapper.find('[data-testid="markup-list-row-ann-s2"]').exists()).toBe(true);
    } finally {
      window.history.replaceState({}, '', '/');
      wrapper.unmount();
    }
  });
});
