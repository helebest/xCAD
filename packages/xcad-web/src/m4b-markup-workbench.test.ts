import {
  MARKUP_KINDS,
  MarkupSessionManager,
  createLocalAnnotation,
  type XCadClient,
} from '@xcad/sdk';
import { flushPromises, mount } from '@vue/test-utils';
import { describe, expect, it, vi } from 'vitest';
import { nextTick } from 'vue';
import App from './App.vue';
import { makeStubDrawingDetail, openStubDrawingInApp } from './test-workbench-stub';
import BookmarkPanel from './components/BookmarkPanel.vue';
import ClearMarkupsConfirmDialog from './components/ClearMarkupsConfirmDialog.vue';
import MarkupCanvasOverlay from './components/MarkupCanvasOverlay.vue';
import MarkupListPanel from './components/MarkupListPanel.vue';
import MarkupSelectionCapsule from './components/MarkupSelectionCapsule.vue';
import MarkupToolSubPanel from './components/MarkupToolSubPanel.vue';
import { SnapshotBlobLruCache } from './snapshot-blob-cache';
import { drawMarkupOverlay } from './markup-overlay';

function createStubClient(role: 'admin' | 'reviewer' | 'designer' | 'viewer' = 'reviewer'): XCadClient {
  return {
    isDisposed: () => false,
    dispose: vi.fn(),
    destroy: vi.fn(),
    getCoreHandshake: vi.fn(async () => 'XCF1:v1'),
    checkServerHealth: vi.fn(async () => ({ status: 'ok', engine: 'xcad-server', xcfVersion: 1 })),
    listDrawings: vi.fn(async () => []),
    uploadDrawingWithAssets: vi.fn(async () => makeStubDrawingDetail()),
    fetchLayoutXcf: vi.fn(async () => new Uint8Array(64).buffer),
    listRevisions: vi.fn(async () => []),
    getDrawing: vi.fn(async () => {
      throw new Error('not found');
    }),
    getSession: vi.fn(async () => ({
      authMode: 'open',
      userSub: 'u-test',
      userName: '测试审图员',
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
    })),
    listAnnotations: vi.fn(async () => []),
    createAnnotation: vi.fn(),
    patchAnnotation: vi.fn(),
    deleteAnnotation: vi.fn(),
    clearAnnotations: vi.fn(async () => ({ clearedCount: 0 })),
    listBookmarks: vi.fn(async () => []),
    createBookmark: vi.fn(),
    renameBookmark: vi.fn(),
    deleteBookmark: vi.fn(),
  } as unknown as XCadClient;
}

describe('M4b Markup, Grips, Stamps & Bookmarks Workbench UI', () => {
  it('renders the 11 canonical Stitch MarkupKind tools (including photo-pin) without 更多图形 drawer, omits text bordered toggle, 8 semantic colors, 4 stroke widths, and StampPickerPopover', async () => {
    const wrapper = mount(MarkupToolSubPanel, {
      props: {
        open: true,
        activeKind: 'text',
        activeColor: 'red',
        activeLineWidth: 2,
        stampPickerOpen: false,
        stampPreset: 'approved',
        stampCustomTitle: '自定义审图',
        stampCustomAuthor: '审图员',
        stampCustomDate: '2026-12-01',
        markupsVisible: true,
        ledgerOpen: false,
        itemCount: 0,
        canCreateAnnotation: true,
      },
    });

    expect(wrapper.find('[data-testid="btn-markup-undo"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="btn-markup-redo"]').exists()).toBe(false);

    // Backend/SDK preserves all 17 MarkupKinds, while MarkupToolSubPanel exposes ONLY the 11 Stitch grid tools + Hide/Show (no 更多图形 drawer)
    expect(MARKUP_KINDS.length).toBe(17);
    expect(wrapper.find('[data-testid="btn-markup-more-tools"]').exists()).toBe(false);
    for (const kind of [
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
    ]) {
      expect(wrapper.find(`[data-testid="markup-tool-${kind}"]`).exists()).toBe(true);
    }
    for (const hiddenKind of [
      'rev-cloud-rect',
      'circle',
      'polygon',
      'polyline',
      'leader-ortho',
      'highlighter',
    ]) {
      expect(wrapper.find(`[data-testid="markup-tool-${hiddenKind}"]`).exists()).toBe(false);
    }
    expect(wrapper.find('[data-testid="markup-tool-photo-pin"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="markup-text-bordered"]').exists()).toBe(false);
    for (const c of ['red', 'amber', 'yellow', 'emerald', 'cyan', 'blue', 'violet', 'contrast']) {
      expect(wrapper.find(`[data-testid="markup-color-${c}"]`).exists()).toBe(true);
    }
    for (const w of [1, 2, 3, 5]) {
      expect(wrapper.find(`[data-testid="markup-width-${w}"]`).exists()).toBe(true);
    }

    await wrapper.setProps({ activeKind: 'stamp', stampPickerOpen: true });
    expect(wrapper.find('[data-testid="stamp-picker-popover"]').exists()).toBe(true);
    for (const p of ['approved', 'revise', 'urgent', 'void', 'countersign', 'custom']) {
      expect(wrapper.find(`[data-testid="stamp-preset-${p}"]`).exists()).toBe(true);
    }

    await wrapper.setProps({ stampPreset: 'custom' });
    expect(wrapper.find('[data-testid="stamp-custom-title"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="stamp-custom-author"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="stamp-custom-date"]').exists()).toBe(true);
    wrapper.unmount();
  });

  it('enforces native <dialog> default Cancel focus and role-based disabling in ClearMarkupsConfirmDialog', async () => {
    const designerWrapper = mount(ClearMarkupsConfirmDialog, {
      props: {
        open: true,
        layoutName: 'Model',
        markupCount: 3,
        canManageAnnotation: false,
      },
      attachTo: document.body,
    });
    await nextTick();

    const dialog = designerWrapper.get('dialog[data-testid="clear-markups-dialog"]');
    expect(dialog.attributes('role')).toBeUndefined();
    expect(dialog.attributes('aria-modal')).toBeUndefined();
    expect(designerWrapper.find('[data-testid="clear-markups-role-warning"]').exists()).toBe(true);
    expect(
      (designerWrapper.get('[data-testid="btn-confirm-clear-markups"]').element as HTMLButtonElement)
        .disabled,
    ).toBe(true);
    expect(document.activeElement).toBe(
      designerWrapper.get('[data-testid="btn-cancel-clear-markups"]').element,
    );
    designerWrapper.unmount();

    const reviewerWrapper = mount(ClearMarkupsConfirmDialog, {
      props: {
        open: true,
        layoutName: 'Model',
        markupCount: 3,
        canManageAnnotation: true,
      },
      attachTo: document.body,
    });
    await nextTick();
    expect(reviewerWrapper.find('[data-testid="clear-markups-role-warning"]').exists()).toBe(false);
    expect(
      (reviewerWrapper.get('[data-testid="btn-confirm-clear-markups"]').element as HTMLButtonElement)
        .disabled,
    ).toBe(false);
    reviewerWrapper.unmount();
  });

  it('supports bookmark create, rename, jump, and delete in BookmarkPanel', async () => {
    const wrapper = mount(BookmarkPanel, {
      props: {
        open: true,
        activeLayoutName: 'Model',
        canManageBookmarks: true,
        bookmarks: [
          {
            bookmarkId: 'bm-1',
            docId: 'doc-1',
            layoutName: 'Model',
            title: '核心筒',
            bboxWcs: [0, 0, 100, 80],
            authorName: '审图员',
            createdAtMs: 100,
          },
        ],
      },
    });

    await wrapper.get('[data-testid="bookmark-title-input"]').setValue('南立面节点');
    await wrapper.get('[data-testid="btn-save-bookmark"]').trigger('click');
    expect(wrapper.emitted('create')?.[0]).toEqual(['南立面节点']);

    await wrapper.get('[data-testid="bookmark-jump-bm-1"]').trigger('click');
    expect(wrapper.emitted('jump')?.[0]?.[0]).toMatchObject({ bookmarkId: 'bm-1' });

    await wrapper.get('[data-testid="btn-rename-bookmark-bm-1"]').trigger('click');
    await wrapper.get('[data-testid="bookmark-rename-input"]').setValue('核心筒剪力墙');
    await wrapper.get('[data-testid="btn-confirm-bookmark-rename"]').trigger('click');
    expect(wrapper.emitted('rename')?.[0]).toEqual(['bm-1', '核心筒剪力墙']);

    await wrapper.get('[data-testid="btn-delete-bookmark-bm-1"]').trigger('click');
    expect(wrapper.emitted('remove')?.[0]).toEqual(['bm-1']);
  });

  it('orders the 7 left-tool-rail items per ui_design_rules.md, enforces 5-way mode mutual exclusion, Escape unwind, and shields Ctrl+Z inside editable inputs', async () => {
    const client = createStubClient('reviewer');
    const wrapper = mount(App, {
      props: { client, initialView: 'workbench' },
      attachTo: document.body,
    });
    await flushPromises();
    await openStubDrawingInApp(wrapper);

    const rail = wrapper.get('[data-testid="left-tool-rail"]');
    expect(rail.classes().join(' ')).toContain('overflow-y-auto');
    const railTestIds = rail.findAll('button').map((b) => b.attributes('data-testid'));
    expect(railTestIds).toEqual([
      'tool-fullscreen',
      'tool-fit',
      'tool-zoom-window',
      'tool-pan',
      'tool-measure',
      'tool-markup',
      'tool-search',
      'tool-bookmarks',
    ]);

    // Shortcut 'a' activates markup mode; 'm' mutually excludes markup and activates measure
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'a', cancelable: true }));
    await nextTick();
    expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(true);
    expect(wrapper.get('[data-testid="tool-markup"]').attributes('aria-pressed')).toBe('true');

    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'm', cancelable: true }));
    await nextTick();
    expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(true);

    // Shortcut 'a' again switches cleanly from measure back to markup
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'a', cancelable: true }));
    await nextTick();
    expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(true);

    // Shortcut 'b' opens BookmarkPanel on left-rail (single-focus exits markup mode cleanly) while keeping desktop LayerPanel open
    await wrapper.get('[data-testid="btn-layer-manager"]').trigger('click');
    expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(true);
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'b', cancelable: true }));
    await nextTick();
    expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="bookmark-panel"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(false);
    expect(wrapper.get('[data-testid="tool-bookmarks"]').attributes('aria-pressed')).toBe('true');
    expect(wrapper.get('[data-testid="tool-markup"]').attributes('aria-pressed')).toBe('false');
    expect(wrapper.get('[data-testid="tool-pan"]').attributes('aria-pressed')).toBe('false');

    // Ctrl+Z inside editable input MUST NOT be intercepted (defaultPrevented === false)
    const bmInput = wrapper.get('[data-testid="bookmark-title-input"]').element as HTMLInputElement;
    bmInput.focus();
    const inputUndo = new KeyboardEvent('keydown', {
      key: 'z',
      ctrlKey: true,
      bubbles: true,
      cancelable: true,
    });
    bmInput.dispatchEvent(inputUndo);
    expect(inputUndo.defaultPrevented).toBe(false);

    // Deterministic Escape unwind: bookmark panel (returns to 平移) -> layer panel; then markup stamp popover -> markup mode
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
    await nextTick();
    expect(wrapper.find('[data-testid="bookmark-panel"]').exists()).toBe(false);
    expect(wrapper.get('[data-testid="tool-pan"]').attributes('aria-pressed')).toBe('true');
    expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(true);
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
    await nextTick();
    expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(false);

    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'a', cancelable: true }));
    await nextTick();
    expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(true);
    await wrapper.get('[data-testid="markup-tool-stamp"]').trigger('click');
    expect(wrapper.find('[data-testid="stamp-picker-popover"]').exists()).toBe(true);

    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
    await nextTick();
    expect(wrapper.find('[data-testid="stamp-picker-popover"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(true);

    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
    await nextTick();
    expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(false);
    expect(wrapper.get('[data-testid="tool-pan"]').attributes('aria-pressed')).toBe('true');

    // Re-open BookmarkPanel and verify Escape closes it cleanly back to 平移
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'b', cancelable: true }));
    await nextTick();
    expect(wrapper.find('[data-testid="bookmark-panel"]').exists()).toBe(true);
    expect(wrapper.get('[data-testid="tool-bookmarks"]').attributes('aria-pressed')).toBe('true');
    expect(wrapper.get('[data-testid="tool-pan"]').attributes('aria-pressed')).toBe('false');
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
    await nextTick();
    expect(wrapper.find('[data-testid="bookmark-panel"]').exists()).toBe(false);
    expect(wrapper.get('[data-testid="tool-pan"]').attributes('aria-pressed')).toBe('true');

    wrapper.unmount();
  });

  it('guards CJK IME Enter composition in MarkupCanvasOverlay, honors canDeleteSelected in MarkupSubToolbar, and preserves opacity 0 in drawMarkupsOverlay', async () => {
    const fakeCamera = {
      viewportWidth: 800,
      viewportHeight: 600,
      scale: 1,
      worldToScreen: (x: number, y: number): [number, number] => [x + 400, 300 - y],
    };

    const fakeManager = new MarkupSessionManager();
    const overlayWrapper = mount(MarkupCanvasOverlay, {
      props: {
        camera: fakeCamera as never,
        cameraVersion: 1,
        manager: fakeManager,
        markupVersion: 1,
        visible: true,
        items: [],
        selectedId: null,
        draft: null,
        getViewportClipPolygonWcs: () => null,
        inlineEditor: {
          kind: 'rev-cloud-leader',
          worldPos: [10, 20],
          value: '测试',
          placeholder: '输入审图意见',
          borderStyle: 'all-border',
          strokeCssColor: 'var(--color-markup-red)',
          textCssColor: 'var(--color-markup-contrast)',
          fontPx: 14,
          anchorAlign: 'center',
        },
      },
      attachTo: document.body,
    });
    await nextTick();

    // F1 & F5: frameless multiline <textarea> with aria-label and ZERO solid white 确定 button
    expect(overlayWrapper.find('[data-testid="btn-commit-inline-markup-text"]').exists()).toBe(false);
    const inputWrapper = overlayWrapper.get('[data-testid="markup-inline-text-input"]');
    const inputEl = inputWrapper.element;
    expect(inputEl.tagName).toBe('TEXTAREA');
    expect(inputWrapper.attributes('aria-label')).toBe('批注文字内容');

    // Shift+Enter inserts newline without committing
    const shiftEnter = new KeyboardEvent('keydown', {
      key: 'Enter',
      shiftKey: true,
      isComposing: false,
      bubbles: true,
      cancelable: true,
    });
    inputEl.dispatchEvent(shiftEnter);
    await nextTick();
    expect(overlayWrapper.emitted('commitInlineText')).toBeUndefined();

    const imeEnter = new KeyboardEvent('keydown', {
      key: 'Enter',
      isComposing: true,
      bubbles: true,
      cancelable: true,
    });
    inputEl.dispatchEvent(imeEnter);
    await nextTick();
    expect(overlayWrapper.emitted('commitInlineText')).toBeUndefined();

    // IME-dismiss Escape must NOT emit cancelInlineText and must NOT bubble to window
    let bubbledEscape = false;
    const onWinKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') bubbledEscape = true;
    };
    window.addEventListener('keydown', onWinKeyDown);
    const imeEsc = new KeyboardEvent('keydown', {
      key: 'Escape',
      isComposing: true,
      bubbles: true,
      cancelable: true,
    });
    inputEl.dispatchEvent(imeEsc);
    await nextTick();
    window.removeEventListener('keydown', onWinKeyDown);
    expect(overlayWrapper.emitted('cancelInlineText')).toBeUndefined();
    expect(bubbledEscape).toBe(false);

    const plainEnter = new KeyboardEvent('keydown', {
      key: 'Enter',
      isComposing: false,
      bubbles: true,
      cancelable: true,
    });
    inputEl.dispatchEvent(plainEnter);
    await nextTick();
    expect(overlayWrapper.emitted('commitInlineText')).toHaveLength(1);
    overlayWrapper.unmount();

    // Designer ownership gate: selected markup owned by another user hides delete button in MarkupSelectionCapsule
    const capsuleWrapper = mount(MarkupSelectionCapsule, {
      props: {
        open: true,
        item: createLocalAnnotation({
          annotationId: 'ann-other',
          docId: 'doc-1',
          layoutName: 'Model',
          kind: 'rect',
          params: [0, 0, 10, 10],
          authorSub: 'other-user',
        }),
        leftPx: 200,
        topPx: 140,
        canDelete: false,
      },
    });
    expect(capsuleWrapper.find('[data-testid="btn-selection-capsule-delete"]').exists()).toBe(false);
    capsuleWrapper.unmount();

    // Opacity 0 must be respected (not coerced to 1 via `|| 1`)
    const recordedAlphas: number[] = [];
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
      setLineDash: vi.fn(),
      measureText: vi.fn(() => ({ width: 20 })),
      strokeStyle: '',
      fillStyle: '',
      lineWidth: 1,
      lineCap: 'round',
      lineJoin: 'round',
      font: '',
      textAlign: 'left',
      textBaseline: 'alphabetic',
      set globalAlpha(v: number) {
        recordedAlphas.push(v);
      },
      get globalAlpha(): number {
        return recordedAlphas[recordedAlphas.length - 1] ?? 1;
      },
    };
    const fakeCanvas = {
      width: 800,
      height: 600,
      getBoundingClientRect: () => ({ width: 800, height: 600 }),
      getContext: () => mockCtx,
    } as unknown as HTMLCanvasElement;

    const invisibleLine = createLocalAnnotation({
      annotationId: 'ann-zero-alpha',
      docId: 'doc-1',
      createdRevId: 'rev-1',
      anchoredRevId: 'rev-1',
      layoutName: 'Model',
      kind: 'line',
      params: [0, 0, 100, 0],
      anchor: {
        mode: 'manual_wcs',
        entityHandleHex: '0000000000000000',
        viewportId: 0,
        entityGeomHash32: 0,
        entityBboxWcs: null,
        anchorWcs: [0, 0],
      },
      style: { color: 'red', lineWidthPx: 2, opacity: 0 },
      contentText: '',
      authorSub: 'u-1',
      authorName: '审图员',
      authorRole: 'reviewer',
    });

    const stubManager = {
      getActiveGripDrag: () => null,
      tessellate: () => ({
        lines: new Float64Array([0, 0, 100, 0]),
        fills: new Float64Array([]),
        grips: [],
        bounds: [0, 0, 100, 0] as [number, number, number, number],
      }),
    } as unknown as MarkupSessionManager;

    drawMarkupOverlay(
      fakeCanvas,
      fakeCamera as never,
      stubManager,
      [invisibleLine],
      null,
      true,
      null,
      () => null,
    );
    expect(recordedAlphas).toContain(0);
  });

  it('renders photo-pin attachment thumbnails in MarkupListPanel and emits openPhotoLightbox on click', async () => {
    const client = createStubClient('reviewer');
    const cache = new SnapshotBlobLruCache();
    const photoItem = createLocalAnnotation({
      annotationId: 'ann-photo-web-1',
      docId: 'doc-1',
      layoutName: 'Model',
      kind: 'photo-pin',
      params: [100, 200, 12],
      contentText: '外墙渗漏点',
      attachments: [
        { imageUrl: 'data:image/png;base64,iVBORw0KGgo=', caption: '正面' },
        { imageUrl: 'data:image/png;base64,iVBORw0KGgo=', caption: '近景' },
      ],
    });

    const listWrapper = mount(MarkupListPanel, {
      props: {
        open: true,
        items: [photoItem],
        selectedId: 'ann-photo-web-1',
        canReplyAnnotation: true,
        canManageAnnotation: true,
        client,
        snapshotCache: cache,
        activeDocId: 'doc-1',
        activeRevNo: 1,
      },
    });
    await nextTick();

    expect(listWrapper.find('[data-testid="markup-photo-attachments-ann-photo-web-1"]').exists()).toBe(true);
    expect(listWrapper.find('[data-testid="markup-photo-thumb-ann-photo-web-1-0"]').exists()).toBe(true);
    expect(listWrapper.find('[data-testid="markup-photo-thumb-ann-photo-web-1-1"]').exists()).toBe(true);

    await listWrapper.get('[data-testid="markup-photo-thumb-ann-photo-web-1-1"]').trigger('click');
    const emitted = listWrapper.emitted('openPhotoLightbox');
    expect(emitted).toHaveLength(1);
    expect(emitted?.[0]?.[0]).toMatchObject({ index: 1 });
    listWrapper.unmount();

    // QA Regression #5(c): prefetch budget across many photo-pin items must stay bounded (<= 12) so 32-slot LRU is never thrashed
    const fetchSpy = vi.fn(async () => new Blob([new Uint8Array([1, 2, 3])], { type: 'image/png' }));
    const boundedClient = {
      ...createStubClient('reviewer'),
      fetchSnapshotBlob: fetchSpy,
    } as unknown as XCadClient;
    const boundedCache = new SnapshotBlobLruCache();
    const manyPhotoItems = Array.from({ length: 6 }, (_, itemIdx) =>
      createLocalAnnotation({
        annotationId: `ann-many-${itemIdx}`,
        docId: 'doc-1',
        layoutName: 'Model',
        kind: 'photo-pin',
        params: [itemIdx * 10, 0, 8],
        attachments: Array.from({ length: 10 }, (_, attIdx) => ({
          snapshotHashHex: `${itemIdx.toString(16).padStart(8, '0')}${attIdx.toString(16).padStart(8, '0')}`,
          caption: `p-${itemIdx}-${attIdx}`,
        })),
      }),
    );
    const boundedWrapper = mount(MarkupListPanel, {
      props: {
        open: true,
        items: manyPhotoItems,
        selectedId: 'ann-many-0',
        canReplyAnnotation: true,
        canManageAnnotation: true,
        client: boundedClient,
        snapshotCache: boundedCache,
        activeDocId: 'doc-1',
        activeRevNo: 1,
      },
    });
    await flushPromises();
    expect(fetchSpy.mock.calls.length).toBeGreaterThan(0);
    expect(fetchSpy.mock.calls.length).toBeLessThanOrEqual(12);
    boundedWrapper.unmount();
  });

  it('renders open CW/CCW freehand rev-cloud drafts and >=11-param freehand rev-cloud-leader labels in drawMarkupOverlay', async () => {
    const manager = new MarkupSessionManager();
    await manager.ensureReady();
    try {
      const filledTexts: Array<{ text: string; x: number; y: number; align: string }> = [];
      let strokeCount = 0;
      const moveTos: Array<[number, number]> = [];
      const mockCtx = {
        setTransform: vi.fn(),
        scale: vi.fn(),
        translate: vi.fn(),
        clearRect: vi.fn(),
        save: vi.fn(),
        restore: vi.fn(),
        beginPath: vi.fn(),
        moveTo: vi.fn((x: number, y: number) => moveTos.push([x, y])),
        lineTo: vi.fn(),
        closePath: vi.fn(),
        stroke: vi.fn(() => {
          strokeCount += 1;
        }),
        fill: vi.fn(),
        clip: vi.fn(),
        rect: vi.fn(),
        fillRect: vi.fn(),
        strokeRect: vi.fn(),
        fillText: vi.fn((text: string, x: number, y: number) => {
          filledTexts.push({ text, x, y, align: mockCtx.textAlign });
        }),
        arc: vi.fn(),
        rotate: vi.fn(),
        setLineDash: vi.fn(),
        measureText: vi.fn(() => ({ width: 40 })),
        strokeStyle: '',
        fillStyle: '',
        lineWidth: 1,
        lineJoin: 'round',
        lineCap: 'round',
        globalAlpha: 1,
        font: '',
        textAlign: 'left',
        textBaseline: 'alphabetic',
      };
      const canvas = {
        width: 400,
        height: 300,
        getContext: () => mockCtx,
      } as unknown as HTMLCanvasElement;
      const camera = {
        viewportWidth: 400,
        viewportHeight: 300,
        scale: 1,
        worldToScreen: (wx: number, wy: number): [number, number] => [wx, 300 - wy],
      } as unknown as Parameters<typeof drawMarkupOverlay>[1];

      // 1. Open CW & CCW freehand rev-cloud drafts both stroke outward-bulging segments
      const ccwDraftPts: Array<[number, number]> = [
        [50, 50],
        [150, 50],
        [150, 130],
        [50, 130],
      ];
      const cwDraftPts: Array<[number, number]> = [...ccwDraftPts].reverse();
      for (const pts of [ccwDraftPts, cwDraftPts]) {
        strokeCount = 0;
        moveTos.length = 0;
        drawMarkupOverlay(
          canvas,
          camera,
          manager,
          [],
          null,
          true,
          {
            kind: 'rev-cloud-poly',
            params: [],
            style: {
              color: 'red',
              lineWidthPx: 2,
              opacity: 1,
              fontSizePx: 14,
              bordered: false,
            },
            contentText: '',
            openCloudDraft: { chordLen: 14, points: pts },
          },
          undefined,
          undefined,
          { dprOverride: 1 },
        );
        expect(strokeCount).toBe(1);
        expect(moveTos.length).toBeGreaterThan(10);
        expect(Math.max(...moveTos.map((p) => p[0]))).toBeGreaterThan(151);
      }

      // 2. >=11-param freehand rev-cloud-leader renders label at (params[3], params[4]) with left/right alignment
      const freeLeaderRight = createLocalAnnotation({
        annotationId: 'ann-free-leader-right',
        docId: 'doc-1',
        layoutName: 'Model',
        kind: 'rev-cloud-leader',
        params: [14, 10, 24, 200, 120, 50, 50, 120, 50, 120, 110, 50, 110],
        contentText: '右侧自由云线意见',
      });
      const freeLeaderLeft = createLocalAnnotation({
        annotationId: 'ann-free-leader-left',
        docId: 'doc-1',
        layoutName: 'Model',
        kind: 'rev-cloud-leader',
        params: [14, 10, 24, 10, 120, 50, 50, 120, 50, 120, 110, 50, 110],
        contentText: '左侧自由云线意见',
      });
      drawMarkupOverlay(
        canvas,
        camera,
        manager,
        [freeLeaderRight, freeLeaderLeft],
        null,
        true,
        null,
        undefined,
        undefined,
        { dprOverride: 1 },
      );
      const rightLabel = filledTexts.find((t) => t.text === '右侧自由云线意见');
      const leftLabel = filledTexts.find((t) => t.text === '左侧自由云线意见');
      expect(rightLabel).toBeDefined();
      expect(rightLabel!.align).toBe('left');
      expect(rightLabel!.x).toBe(206);
      expect(leftLabel).toBeDefined();
      expect(leftLabel!.align).toBe('right');
      expect(leftLabel!.x).toBe(4);

      // 3. Borderless plain text (params[4]=0) must NOT clip or pass maxWidth to fillText;
      //    historical bordered text (params[4]=1) keeps clip + maxWidth box containment.
      const fillTextArgs: Array<unknown[]> = [];
      mockCtx.fillText = vi.fn((...args: unknown[]) => {
        fillTextArgs.push(args);
      });
      mockCtx.clip.mockClear();
      const plainText = createLocalAnnotation({
        annotationId: 'ann-plain-text-noclip',
        docId: 'doc-1',
        layoutName: 'Model',
        kind: 'text',
        params: [10, 10, 76, 31, 0],
        contentText: '核对暖通风管净高尺寸',
      });
      drawMarkupOverlay(canvas, camera, manager, [plainText], null, true, null, undefined, undefined, {
        dprOverride: 1,
      });
      expect(mockCtx.clip).not.toHaveBeenCalled();
      expect(fillTextArgs.length).toBe(1);
      expect(fillTextArgs[0]!.length).toBe(3); // (label, x, y) — NO maxWidth squishing!

      fillTextArgs.length = 0;
      mockCtx.clip.mockClear();
      const histBorderedText = createLocalAnnotation({
        annotationId: 'ann-hist-bordered-text',
        docId: 'doc-1',
        layoutName: 'Model',
        kind: 'text',
        params: [10, 10, 76, 31, 1],
        contentText: '历史带框文字',
      });
      drawMarkupOverlay(
        canvas,
        camera,
        manager,
        [histBorderedText],
        null,
        true,
        null,
        undefined,
        undefined,
        { dprOverride: 1 },
      );
      expect(mockCtx.clip).toHaveBeenCalledTimes(1);
      expect(fillTextArgs.length).toBe(1);
      expect(fillTextArgs[0]!.length).toBe(4); // (label, x, y, maxWidth)
    } finally {
      manager.dispose();
    }
  });
});
