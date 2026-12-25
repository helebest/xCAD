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
import MarkupListPanel from './components/MarkupListPanel.vue';
import MarkupSelectionCapsule from './components/MarkupSelectionCapsule.vue';
import MarkupToolSubPanel from './components/MarkupToolSubPanel.vue';
import StampPickerPopover from './components/StampPickerPopover.vue';
import {
  computeMarkupTextBoxWcs,
  drawMarkupOverlay,
  readCanvasSansFont,
  resolveMarkupColor,
  shouldConsumePostCloudCloseClick,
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
            roleLabel: null,
            capabilities:
              role === 'viewer'
                ? ['drawing:read']
                : role === 'designer'
                  ? ['drawing:read', 'annotation:create', 'annotation:reply']
                  : [
                      'drawing:read',
                      'drawing:upload',
                      'drawing:delete',
                      'drawing:export',
                      'bookmark:manage',
                      'annotation:create',
                      'annotation:reply',
                      'annotation:manage',
                    ],
            watermarkEnforced: false,
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
      if (url.endsWith('/api/v1/drawings/stub-doc-1')) {
        return new Response(
          JSON.stringify({
            docId: 'stub-doc-1',
            title: 'stub-sheet.dxf',
            revId: 'rev-stub-doc-1',
            revNo: 1,
            sourceSha256: 'sha-stub-doc-1',
            sourceFormat: 'dxf',
            status: 'ready',
            createdAtMs: 1_700_000_000_000,
            layouts: [
              {
                layoutId: 'lay-stub-doc-1-model',
                layoutIndex: 0,
                name: 'Model',
                isPaper: false,
                primCount: 16,
                xcfRawLen: 64,
                xcfStoredLen: 64,
                etag: 'etag-stub-doc-1',
                xcfUrl: '/api/v1/drawings/stub-doc-1/layouts/lay-stub-doc-1-model/xcf',
              },
            ],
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
        canCreateAnnotation: true,
        stampPickerOpen: false,
        stampPreset: 'urgent',
        stampCustomTitle: '审图复核',
        stampCustomAuthor: '张工',
        stampCustomDate: '2026-12-20',
      },
    });

    const aside = wrapper.get('[data-testid="markup-tool-subpanel"]');
    expect(aside.classes()).toContain('w-[228px]');
    expect(aside.classes()).toContain('left-[90px]');
    expect(aside.classes().join(' ')).toContain('var(--xcad-left-rail-top');
    expect(aside.get('h2').text().trim()).toBe('批注');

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
    // F12: labeled grid tool buttons carry zero redundant native title attributes
    for (const toolBtn of gridButtons.slice(0, 11)) {
      expect(toolBtn.attributes('title')).toBeUndefined();
    }

    // Dynamic hint & single-row sticky ledger footer pinned outside scroller (no 完成批注 button)
    expect(wrapper.get('[data-testid="markup-step-hint"]').text()).toContain('拖动绘制云线');
    const scrollerEl = wrapper.get('.xcad-scroller').element;
    expect(wrapper.find('[data-testid="btn-markup-done"]').exists()).toBe(false);
    expect(scrollerEl.contains(wrapper.get('[data-testid="toggle-markup-ledger"]').element)).toBe(false);

    // Toggle Hide/Show label flips between 隐藏 and 显示 as a neutral action button (no aria-pressed, no amber selected state)
    const toggleVisibleBtn = wrapper.get('[data-testid="btn-markup-toggle-visible"]');
    for (const [visible, expectedText, expectedAriaLabel] of [
      [true, '隐藏', '隐藏全部批注'],
      [false, '显示', '显示全部批注'],
    ] as const) {
      await wrapper.setProps({ markupsVisible: visible });
      expect(toggleVisibleBtn.text().trim()).toBe(expectedText);
      expect(toggleVisibleBtn.attributes('aria-label')).toBe(expectedAriaLabel);
      expect(toggleVisibleBtn.attributes('aria-pressed')).toBeUndefined();
      const classes = toggleVisibleBtn.classes();
      expect(classes).toContain('border-border');
      expect(classes).toContain('bg-surface-dim');
      expect(classes).toContain('text-text-secondary');
      expect(classes).not.toContain('border-focus-accent-border');
      expect(classes).not.toContain('bg-focus-accent-surface');
      expect(classes).not.toContain('text-focus-accent');
      expect(classes).not.toContain('font-medium');
    }

    // Bottom ledger switch shows harmonious sans tabular-nums count (no mono Badge) and emits update:ledgerOpen
    const countEl = wrapper.get('[data-testid="markup-subpanel-ledger-count"]');
    expect(countEl.text()).toBe('3');
    expect(countEl.classes()).toContain('font-sans');
    expect(countEl.classes()).toContain('text-control');
    expect(countEl.classes()).toContain('leading-none');
    expect(countEl.classes()).toContain('text-text-secondary');
    expect(countEl.classes()).toContain('tabular-nums');
    expect(countEl.classes()).not.toContain('font-mono');
    expect(countEl.classes()).not.toContain('text-meta');
    await wrapper.get('[data-testid="toggle-markup-ledger"]').setValue(true);
    expect(wrapper.emitted('update:ledgerOpen')?.[0]).toEqual([true]);

    // Header omits undo/redo buttons and uses × icon & "关闭批注面板" label (wired to exitMarkupMode in App.vue)
    expect(wrapper.find('[data-testid="btn-markup-undo"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="btn-markup-redo"]').exists()).toBe(false);
    const closeBtn = wrapper.get('[data-testid="btn-markup-subpanel-collapse"]');
    expect(closeBtn.attributes('aria-label')).toBe('关闭批注面板');
    await closeBtn.trigger('click');
    expect(wrapper.emitted('collapse')).toHaveLength(1);

    wrapper.unmount();
  });

  it('orders MarkupToolSubPanel scroller sections top-to-bottom: 3x4 grid -> colors & widths -> 审图 options -> step hint', async () => {
    const wrapper = mount(MarkupToolSubPanel, {
      props: {
        open: true,
        activeKind: 'rev-cloud-leader',
        activeColor: 'red',
        activeLineWidth: 2,
        markupsVisible: true,
        ledgerOpen: false,
        itemCount: 2,
        canCreateAnnotation: true,
        stampPickerOpen: false,
        stampPreset: 'urgent',
        stampCustomTitle: '审图复核',
        stampCustomAuthor: '张工',
        stampCustomDate: '2026-12-20',
      },
    });

    const scrollerEl = wrapper.get('.xcad-scroller').element;
    const toolGridEl = wrapper.get('[role="radiogroup"][aria-label="批注类型选择"]').element;
    const colorGroupEl = wrapper.get('[role="radiogroup"][aria-label="批注颜色"]').element;
    const widthGroupEl = wrapper.get('[role="radiogroup"][aria-label="批注线宽"]').element;
    const reviewOptionsEl = wrapper.get('[data-testid="markup-review-options"]').element;
    const stepHintEl = wrapper.get('[data-testid="markup-step-hint"]').element;

    for (const el of [toolGridEl, colorGroupEl, widthGroupEl, reviewOptionsEl, stepHintEl]) {
      expect(scrollerEl.contains(el)).toBe(true);
    }

    const isBefore = (a: Element, b: Element): boolean =>
      Boolean(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING);

    expect(isBefore(toolGridEl, colorGroupEl)).toBe(true);
    expect(isBefore(colorGroupEl, widthGroupEl)).toBe(true);
    expect(isBefore(widthGroupEl, reviewOptionsEl)).toBe(true);
    expect(isBefore(reviewOptionsEl, stepHintEl)).toBe(true);

    // Sticky footer remains outside scroller (single ledger row, zero 完成批注 button)
    expect(wrapper.find('[data-testid="btn-markup-done"]').exists()).toBe(false);
    expect(scrollerEl.contains(wrapper.get('[data-testid="toggle-markup-ledger"]').element)).toBe(false);

    // Non-review tool omits markup-review-options while keeping grid -> colors -> widths -> step hint
    await wrapper.setProps({ activeKind: 'rect' });
    expect(wrapper.find('[data-testid="markup-review-options"]').exists()).toBe(false);
    expect(isBefore(toolGridEl, colorGroupEl)).toBe(true);
    expect(isBefore(widthGroupEl, stepHintEl)).toBe(true);

    wrapper.unmount();
  });

  it('inlines 审图 5-shape & 3-border selectors across Stage 1/2/3, dynamic hints for all 11 tools, and viewer read-only guard in MarkupToolSubPanel (F2, F3, F7, F13)', async () => {
    const wrapper = mount(MarkupToolSubPanel, {
      props: {
        open: true,
        activeKind: 'rev-cloud-leader',
        activeColor: 'red',
        activeLineWidth: 2,
        markupsVisible: true,
        ledgerOpen: false,
        itemCount: 1,
        canCreateAnnotation: true,
        stampPickerOpen: false,
        stampPreset: 'urgent',
        stampCustomTitle: '审图复核',
        stampCustomAuthor: '张工',
        stampCustomDate: '2026-12-20',
        reviewShape: 'rect-cloud',
        reviewBorderStyle: 'all-border',
        reviewStage: 1,
        leaderStage: 1,
        cloudHasDraft: false,
        textEditing: false,
        transientHint: null,
      },
    });

    // Zero MarkupContextBottomBar anywhere; both 5 shapes and 3 borders live inline across Stage 1, 2, AND 3
    expect(wrapper.find('[data-testid="markup-context-bottom-bar"]').exists()).toBe(false);
    for (const s of MARKUP_REVIEW_REGION_SHAPES) {
      expect(wrapper.find(`[data-testid="review-shape-${s}"]`).exists()).toBe(true);
    }
    for (const b of MARKUP_TEXT_BORDER_STYLES) {
      expect(wrapper.find(`[data-testid="review-border-${b}"]`).exists()).toBe(true);
    }
    await wrapper.get('[data-testid="review-shape-ellipse"]').trigger('click');
    expect(wrapper.emitted('update:reviewShape')?.[0]).toEqual(['ellipse']);

    // Stage 2 & Stage 3 keep both shape & border selectors mounted and update dynamic hint
    await wrapper.setProps({ reviewStage: 2 });
    expect(wrapper.get('[data-testid="markup-step-hint"]').text()).toContain('意见框位置');
    await wrapper.setProps({ reviewStage: 3 });
    expect(wrapper.get('[data-testid="markup-step-hint"]').text()).toContain('Shift+Enter');
    expect(wrapper.find('[data-testid="review-border-bottom-border"]').exists()).toBe(true);
    await wrapper.get('[data-testid="review-border-bottom-border"]').trigger('click');
    expect(wrapper.emitted('update:reviewBorderStyle')?.[0]).toEqual(['bottom-border']);

    // Transient hint (F13 collinear pick guidance) takes precedence over default tool hint
    await wrapper.setProps({ reviewStage: 1, transientHint: '请拖动或在对角位置点击两点，避免水平或垂直共线' });
    expect(wrapper.get('[data-testid="markup-step-hint"]').text()).toContain('对角位置');

    // Leader 3-step hints & cloud multi-point hint
    await wrapper.setProps({ transientHint: null, activeKind: 'leader-arrow', leaderStage: 1 });
    expect(wrapper.get('[data-testid="markup-step-hint"]').text()).toContain('箭头起点');
    await wrapper.setProps({ leaderStage: 2 });
    expect(wrapper.get('[data-testid="markup-step-hint"]').text()).toContain('文字位置');
    await wrapper.setProps({ leaderStage: 3 });
    expect(wrapper.get('[data-testid="markup-step-hint"]').text()).toContain('Shift+Enter');

    await wrapper.setProps({ activeKind: 'rev-cloud-poly', cloudHasDraft: true });
    expect(wrapper.get('[data-testid="markup-step-hint"]').text()).toBe(
      '依次点击云线顶点，双击或回起点闭合结束',
    );
    expect(wrapper.get('[data-testid="markup-step-hint"]').text()).not.toContain('完成批注');

    // Text tool idle hint omits parenthetical shortcuts; active textEditing keeps full keyboard hint
    await wrapper.setProps({ activeKind: 'text', textEditing: false });
    const idleTextHint = wrapper.get('[data-testid="markup-step-hint"]').text().trim();
    expect(idleTextHint).toBe('点击画布输入文字');
    expect(idleTextHint).not.toMatch(/[()（）]/);
    await wrapper.setProps({ textEditing: true });
    expect(wrapper.get('[data-testid="markup-step-hint"]').text().trim()).toBe(
      '输入批注文字（Enter 确认 · Shift+Enter 换行 · Esc 取消）',
    );
    await wrapper.setProps({ textEditing: false });

    // F7: missing annotation:create disables 8 colors, 4 widths, and 11 drawing tools while keeping 隐藏/显示 & 批注台账 enabled
    await wrapper.setProps({ canCreateAnnotation: false });
    expect(wrapper.get('[data-testid="markup-step-hint"]').text()).toContain('只读权限');
    for (const c of MARKUP_SEMANTIC_COLORS) {
      expect((wrapper.get(`[data-testid="markup-color-${c}"]`).element as HTMLButtonElement).disabled).toBe(true);
    }
    for (const w of MARKUP_STROKE_WIDTHS) {
      expect((wrapper.get(`[data-testid="markup-width-${w}"]`).element as HTMLButtonElement).disabled).toBe(true);
    }
    expect((wrapper.get('[data-testid="markup-tool-rect"]').element as HTMLButtonElement).disabled).toBe(true);
    expect((wrapper.get('[data-testid="btn-markup-toggle-visible"]').element as HTMLButtonElement).disabled).toBe(false);
    expect((wrapper.get('[data-testid="toggle-markup-ledger"]').element as HTMLInputElement).disabled).toBe(false);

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
    // Unified 3-column datum alignment & short-viewport scrollability on StampPickerPopover (F4, P2-d)
    const stampAside = stampWrapper.get('[data-testid="stamp-picker-popover"]');
    expect(stampAside.attributes('class')).toContain('left-[326px]');
    expect(stampAside.attributes('class')).toContain('var(--xcad-left-rail-top');
    expect(stampAside.attributes('class')).toContain(
      'max-h-[calc(100dvh-max(var(--xcad-topbar-offset,60px),var(--xcad-left-rail-top,160px))-72px)]',
    );
    expect(stampAside.get('h2').text().trim()).toBe('审图章样式');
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
        canReplyAnnotation: true,
        canManageAnnotation: false,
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

    // 1. Entering Markup opens left MarkupToolSubPanel with right ledger DEFAULT CLOSED and ZERO bottom context bar
    await wrapper.get('[data-testid="tool-markup"]').trigger('click');
    await nextTick();
    expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="markup-list-panel"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="markup-context-bottom-bar"]').exists()).toBe(false);
    // Switching across rev-cloud-poly, leader-arrow, and rev-cloud-leader NEVER mounts a bottom context bar
    await wrapper.get('[data-testid="markup-tool-leader-arrow"]').trigger('click');
    await nextTick();
    expect(wrapper.find('[data-testid="markup-context-bottom-bar"]').exists()).toBe(false);
    await wrapper.get('[data-testid="markup-tool-rev-cloud-leader"]').trigger('click');
    await nextTick();
    expect(wrapper.find('[data-testid="markup-context-bottom-bar"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="review-shape-rect-cloud"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="review-border-all-border"]').exists()).toBe(true);

    // 2. Clicking active 批注 rail button folds/re-expands sub-panel while keeping continuous markup active
    expect(wrapper.find('[data-testid="btn-markup-done"]').exists()).toBe(false);
    await wrapper.get('[data-testid="tool-markup"]').trigger('click');
    await nextTick();
    expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(false);
    expect(wrapper.get('[data-testid="tool-markup"]').attributes('aria-pressed')).toBe('true');

    await wrapper.get('[data-testid="tool-markup"]').trigger('click');
    await nextTick();
    expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(true);

    // 3. Toggle ledger ON -> remembered across mode exit & re-entry
    await wrapper.get('[data-testid="toggle-markup-ledger"]').setValue(true);
    await nextTick();
    expect(wrapper.find('[data-testid="markup-list-panel"]').exists()).toBe(true);

    // Exit Path 2: header × close button (关闭批注面板) exits cleanly back to 平移, closes ledger & blurs rail/subpanel focus
    const closeSubPanelBtn = wrapper.get('[data-testid="btn-markup-subpanel-collapse"]').element as HTMLButtonElement;
    closeSubPanelBtn.focus();
    await wrapper.get('[data-testid="btn-markup-subpanel-collapse"]').trigger('click');
    await nextTick();
    expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="markup-list-panel"]').exists()).toBe(false);
    expect(wrapper.get('[data-testid="tool-pan"]').attributes('aria-pressed')).toBe('true');
    expect(wrapper.get('[data-testid="tool-markup"]').attributes('aria-pressed')).toBe('false');
    expect(document.activeElement).not.toBe(closeSubPanelBtn);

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
      // Unified narrow-viewport alignment (no context bottom bar reservation needed)
      expect(wrapper.get('[data-testid="markup-tool-subpanel"]').attributes('class')).toContain(
        'max-[640px]:left-[78px]',
      );
      expect(wrapper.get('[data-testid="markup-tool-subpanel"]').attributes('class')).toContain(
        'max-[640px]:top-[var(--xcad-topbar-offset,148px)]',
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

      // F1: suppressDraftTextBox skips duplicate Canvas callout box & fillText while keeping region+leader strokes
      strokeRects.length = 0;
      (mockCtx.fillText as ReturnType<typeof vi.fn>).mockClear();
      (mockCtx.stroke as ReturnType<typeof vi.fn>).mockClear();
      drawMarkupOverlay(
        canvas,
        cam,
        mgr,
        [],
        null,
        true,
        {
          kind: 'rev-cloud-leader',
          params: reviewParams,
          style: ann.style,
          contentText: '正在输入审图意见',
          solidPreview: true,
        },
        undefined,
        undefined,
        { suppressDraftTextBox: true },
      );
      expect(mockCtx.stroke).toHaveBeenCalled();
      expect(strokeRects.length).toBe(0);
      expect(mockCtx.fillText).not.toHaveBeenCalled();

      // Draft plain text is fully suppressed while DOM WYSIWYG editor is active
      (mockCtx.fillText as ReturnType<typeof vi.fn>).mockClear();
      (mockCtx.stroke as ReturnType<typeof vi.fn>).mockClear();
      drawMarkupOverlay(
        canvas,
        cam,
        mgr,
        [],
        null,
        true,
        {
          kind: 'text',
          params: [10, 10, 50, 26, 0],
          style: { color: 'red', lineWidthPx: 2, opacity: 1, fontSizePx: 14, bordered: false },
          contentText: '草稿文字',
        },
        undefined,
        undefined,
        { suppressDraftTextBox: true },
      );
      expect(mockCtx.fillText).not.toHaveBeenCalled();
      expect(mockCtx.stroke).not.toHaveBeenCalled();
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
        roleLabel: null,
        capabilities: [
          'drawing:read',
          'drawing:upload',
          'drawing:delete',
          'drawing:export',
          'bookmark:manage',
          'annotation:create',
          'annotation:reply',
          'annotation:manage',
        ],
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

      // 2. Header has NO undo/redo icons; undo deletion via keyboard Ctrl+Z -> re-creates ann-s2 and MUST NOT tombstone ann-s2!
      expect(wrapper.find('[data-testid="btn-markup-undo"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="btn-markup-redo"]').exists()).toBe(false);
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'z', ctrlKey: true, cancelable: true }));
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

  it('F11/P1-1: keeps photo-pin-lightbox unmounted until opened and disables drawing tools in viewer role inside App.vue (F7)', async () => {
    window.history.replaceState({}, '', '/?docId=stub-doc-1');
    const client = createStubClient('viewer');
    const wrapper = mount(App, {
      props: { client, initialView: 'workbench' },
      attachTo: document.body,
    });
    try {
      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="left-tool-rail"]').exists()).toBe(true);
      });

      // P1-1: photo-pin-lightbox MUST NOT remain mounted in DOM when closed (EI-13 contract)
      expect(wrapper.find('[data-testid="photo-pin-lightbox"]').exists()).toBe(false);

      // F7: viewer role entering Markup sees disabled brushes & explicit read-only hint, while ledger switch stays enabled
      await wrapper.get('[data-testid="tool-markup"]').trigger('click');
      await nextTick();
      expect(wrapper.get('[data-testid="markup-step-hint"]').text()).toContain('只读权限');
      expect(
        (wrapper.get('[data-testid="markup-tool-rev-cloud-leader"]').element as HTMLButtonElement)
          .disabled,
      ).toBe(true);
      expect(
        (wrapper.get('[data-testid="markup-color-red"]').element as HTMLButtonElement).disabled,
      ).toBe(true);
      expect(
        (wrapper.get('[data-testid="btn-markup-toggle-visible"]').element as HTMLButtonElement)
          .disabled,
      ).toBe(false);
    } finally {
      window.history.replaceState({}, '', '/');
      wrapper.unmount();
      client.dispose();
    }
  });

  it('PR #67 review regression: consumes trailing click after closing a rev-cloud-poly draft near its start vertex while permitting normal subsequent clouds', () => {
    const closeState = { atMs: 1000, screenX: 200, screenY: 200 };
    // Real browser 2nd click of double-click (detail >= 2) is always consumed
    expect(shouldConsumePostCloudCloseClick(closeState, 210, 200, 1080, 2)).toBe(true);
    // Synthetic rapid 2nd click (detail = 0 or 1 within 400ms and <= 14px) is consumed
    expect(shouldConsumePostCloudCloseClick(closeState, 212, 200, 1150, 0)).toBe(true);
    // Single click > 14px away starts a new cloud immediately even < 400ms later
    expect(shouldConsumePostCloudCloseClick(closeState, 250, 200, 1150, 1)).toBe(false);
    // Single click at the exact same spot > 400ms later starts a new cloud cleanly
    expect(shouldConsumePostCloudCloseClick(closeState, 200, 200, 1450, 1)).toBe(false);
    // Null state never blocks
    expect(shouldConsumePostCloudCloseClick(null, 200, 200, 1000, 2)).toBe(false);
  });
});
