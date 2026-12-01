import { MARKUP_KINDS, type XCadClient } from '@xcad/sdk';
import { flushPromises, mount } from '@vue/test-utils';
import { describe, expect, it, vi } from 'vitest';
import { nextTick } from 'vue';
import App from './App.vue';
import BookmarkPanel from './components/BookmarkPanel.vue';
import ClearMarkupsConfirmDialog from './components/ClearMarkupsConfirmDialog.vue';
import MarkupSubToolbar from './components/MarkupSubToolbar.vue';

function createStubClient(role: 'admin' | 'reviewer' | 'designer' | 'viewer' = 'reviewer'): XCadClient {
  return {
    isDisposed: () => false,
    dispose: vi.fn(),
    destroy: vi.fn(),
    getCoreHandshake: vi.fn(async () => 'XCF1:v1'),
    checkServerHealth: vi.fn(async () => ({ status: 'ok', engine: 'xcad-server', xcfVersion: 1 })),
    listDrawings: vi.fn(async () => []),
    getDrawing: vi.fn(async () => {
      throw new Error('not found');
    }),
    getSession: vi.fn(async () => ({
      authMode: 'open',
      userSub: 'u-test',
      userName: '测试审图员',
      userRole: role,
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
  it('renders all 16 MarkupKind tools, unified text bordered toggle, 6 semantic colors, and StampPickerPopover', async () => {
    const wrapper = mount(MarkupSubToolbar, {
      props: {
        activeKind: 'text',
        activeColor: 'red',
        textBordered: false,
        stampPickerOpen: false,
        stampPreset: 'approved',
        stampCustomTitle: '自定义审图',
        stampCustomAuthor: '审图员',
        stampCustomDate: '2026-12-01',
        markupsVisible: true,
        hasSelection: false,
        canUndo: false,
        canRedo: false,
        markupCount: 0,
        reviewerRole: 'reviewer',
        hintText: '文字：点击画布放置文字批注',
      },
    });

    for (const kind of MARKUP_KINDS) {
      expect(wrapper.find(`[data-testid="markup-tool-${kind}"]`).exists()).toBe(true);
    }
    expect(wrapper.find('[data-testid="markup-text-bordered"]').exists()).toBe(true);
    for (const c of ['red', 'amber', 'emerald', 'cyan', 'blue', 'violet']) {
      expect(wrapper.find(`[data-testid="markup-color-${c}"]`).exists()).toBe(true);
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
  });

  it('enforces native <dialog> default Cancel focus and role-based disabling in ClearMarkupsConfirmDialog', async () => {
    const designerWrapper = mount(ClearMarkupsConfirmDialog, {
      props: {
        open: true,
        layoutName: 'Model',
        markupCount: 3,
        reviewerRole: 'designer',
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
        reviewerRole: 'reviewer',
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
        canWrite: true,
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
    const wrapper = mount(App, { props: { client }, attachTo: document.body });
    await flushPromises();

    const rail = wrapper.get('[data-testid="left-tool-rail"]');
    expect(rail.classes().join(' ')).toContain('overflow-y-auto');
    const railTestIds = rail.findAll('button').map((b) => b.attributes('data-testid'));
    expect(railTestIds).toEqual([
      'tool-fit',
      'tool-zoom-window',
      'tool-fullscreen',
      'tool-measure',
      'tool-markup',
      'tool-search',
      'tool-bookmarks',
    ]);

    // Shortcut 'a' activates markup mode; 'm' mutually excludes markup and activates measure
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'a', cancelable: true }));
    await nextTick();
    expect(wrapper.find('[data-testid="markup-sub-toolbar"]').exists()).toBe(true);
    expect(wrapper.get('[data-testid="tool-markup"]').attributes('aria-pressed')).toBe('true');

    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'm', cancelable: true }));
    await nextTick();
    expect(wrapper.find('[data-testid="markup-sub-toolbar"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="measure-sub-toolbar"]').exists()).toBe(true);

    // Shortcut 'a' again switches cleanly from measure back to markup
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'a', cancelable: true }));
    await nextTick();
    expect(wrapper.find('[data-testid="measure-sub-toolbar"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="markup-sub-toolbar"]').exists()).toBe(true);

    // Shortcut 'b' opens BookmarkPanel and mutually excludes LayerPanel
    await wrapper.get('[data-testid="btn-layer-manager"]').trigger('click');
    expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(true);
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'b', cancelable: true }));
    await nextTick();
    expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="bookmark-panel"]').exists()).toBe(true);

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

    // Deterministic Escape unwind: stamp popover -> markup mode -> bookmark panel
    await wrapper.get('[data-testid="markup-tool-stamp"]').trigger('click');
    expect(wrapper.find('[data-testid="stamp-picker-popover"]').exists()).toBe(true);

    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
    await nextTick();
    expect(wrapper.find('[data-testid="stamp-picker-popover"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="markup-sub-toolbar"]').exists()).toBe(true);

    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
    await nextTick();
    expect(wrapper.find('[data-testid="markup-sub-toolbar"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="bookmark-panel"]').exists()).toBe(true);

    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
    await nextTick();
    expect(wrapper.find('[data-testid="bookmark-panel"]').exists()).toBe(false);

    wrapper.unmount();
  });
});
