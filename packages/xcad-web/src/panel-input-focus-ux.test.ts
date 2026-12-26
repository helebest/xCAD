import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { mount } from '@vue/test-utils';
import type { BookmarkItem, ViewerLayerState } from '@xcad/sdk';
import { describe, expect, it } from 'vitest';
import { nextTick } from 'vue';
import BookmarkPanel from './components/BookmarkPanel.vue';
import LayerPanel from './components/LayerPanel.vue';
import TextSearchPanel from './components/TextSearchPanel.vue';
import { Input } from './components/ui/input';
import { Select } from './components/ui/select';

describe('Panel Input & Focus UX (Phase 1B)', () => {
  describe('Slice 1: foundation.css global input resets', () => {
    it('hides native search cancel/decoration buttons and cross-platform number spinbuttons globally', () => {
      const foundationCss = readFileSync(
        resolve(__dirname, 'styles/foundation.css'),
        'utf8',
      );

      expect(foundationCss).toMatch(/input\[type=['"]search['"]\]::-webkit-search-cancel-button/);
      expect(foundationCss).toMatch(/input\[type=['"]search['"]\]::-webkit-search-decoration/);
      expect(foundationCss).toMatch(/input\[type=['"]number['"]\]::-webkit-outer-spin-button/);
      expect(foundationCss).toMatch(/input\[type=['"]number['"]\]::-webkit-inner-spin-button/);
      expect(foundationCss).toMatch(/-moz-appearance:\s*textfield/);
      expect(foundationCss).toMatch(/appearance:\s*textfield/);
    });
  });

  describe('Slice 2: Input & Select semantic tokens and numeric typography', () => {
    it('unifies bg-surface-container, text-foreground, placeholder:text-text-muted, option elevation, and font-sans tabular-nums', () => {
      const inputWrap = mount(Input, {
        props: { modelValue: '123.45', numeric: true },
        attrs: { placeholder: '输入数值', 'data-testid': 'num-input' },
      });
      const inputEl = inputWrap.get('[data-testid="num-input"]');
      expect(inputEl.element.tagName).toBe('INPUT');
      expect(inputEl.classes()).toContain('bg-surface-container');
      expect(inputEl.classes()).toContain('text-foreground');
      expect(inputEl.classes()).toContain('placeholder:text-text-muted');
      expect(inputEl.classes()).not.toContain('bg-background');
      expect(inputEl.classes()).not.toContain('placeholder:text-text-secondary');
      expect(inputEl.classes()).toContain('font-sans');
      expect(inputEl.classes()).toContain('tabular-nums');
      expect(inputEl.classes()).not.toContain('font-mono');
      inputWrap.unmount();

      const selectWrap = mount(Select, {
        props: {
          modelValue: 'mm',
          numeric: true,
          options: [
            { value: 'mm', label: '毫米 (mm)' },
            { value: 'm', label: '米 (m)' },
          ],
        },
        attrs: { 'data-testid': 'unit-select' },
      });
      const selectEl = selectWrap.get('[data-testid="unit-select"]');
      expect(selectEl.element.tagName).toBe('SELECT');
      expect(selectEl.classes()).toContain('bg-surface-container');
      expect(selectEl.classes()).toContain('text-foreground');
      expect(selectEl.classes()).not.toContain('bg-background');
      expect(selectEl.classes()).toContain('font-sans');
      expect(selectEl.classes()).toContain('tabular-nums');
      expect(selectEl.classes()).not.toContain('font-mono');

      const options = selectEl.findAll('option');
      expect(options).toHaveLength(2);
      for (const opt of options) {
        expect(opt.classes()).toContain('bg-surface-elevated');
        expect(opt.classes()).toContain('text-foreground');
      }
      selectWrap.unmount();
    });
  });

  describe('Slice 3: Input #prefix slot and clearable affordance', () => {
    it('keeps a bare <input> root without prefix/clearable, and wraps with prefix + 24x24 clear button that clears and re-focuses native <input>', async () => {
      const bareWrap = mount(Input, {
        props: { modelValue: 'hello' },
        attrs: { 'data-testid': 'bare-input' },
      });
      expect(bareWrap.element.tagName).toBe('INPUT');
      expect(bareWrap.attributes('data-testid')).toBe('bare-input');
      bareWrap.unmount();

      const clearableWrap = mount(Input, {
        props: {
          modelValue: '楼梯间',
          clearable: true,
          clearLabel: '清空搜索',
          clearTestId: 'test-input-clear',
        },
        attrs: {
          'data-testid': 'test-input',
          'aria-label': '搜索关键字',
          placeholder: '输入关键字',
        },
        slots: {
          prefix: '<span data-testid="test-prefix-icon">P</span>',
        },
        attachTo: document.body,
      });

      try {
        // Attributes MUST land directly on native <input>, not the outer wrapper
        const nativeInput = clearableWrap.get('[data-testid="test-input"]');
        expect(nativeInput.element.tagName).toBe('INPUT');
        expect(nativeInput.attributes('aria-label')).toBe('搜索关键字');
        expect(nativeInput.attributes('placeholder')).toBe('输入关键字');
        expect(nativeInput.classes()).toContain('pl-7');
        expect(nativeInput.classes()).toContain('pr-7');
        expect(clearableWrap.find('[data-testid="test-prefix-icon"]').exists()).toBe(true);

        // Clear button renders with >= 24x24px hit target (w-6 h-6)
        const clearBtn = clearableWrap.get('[data-testid="test-input-clear"]');
        expect(clearBtn.element.tagName).toBe('BUTTON');
        expect(clearBtn.attributes('aria-label')).toBe('清空搜索');
        expect(clearBtn.classes()).toContain('w-6');
        expect(clearBtn.classes()).toContain('h-6');

        // Clicking clear emits update:modelValue '', emits clear, and immediately re-focuses native <input>
        await clearBtn.trigger('click');
        expect(clearableWrap.emitted('update:modelValue')?.[0]).toEqual(['']);
        expect(clearableWrap.emitted('clear')).toHaveLength(1);
        expect(document.activeElement).toBe(nativeInput.element);

        // When modelValue becomes empty or input is disabled, clear button disappears
        await clearableWrap.setProps({ modelValue: '' });
        expect(clearableWrap.find('[data-testid="test-input-clear"]').exists()).toBe(false);
        expect(nativeInput.classes()).not.toContain('pr-7');

        await clearableWrap.setProps({ modelValue: '楼梯间', disabled: true });
        expect(clearableWrap.find('[data-testid="test-input-clear"]').exists()).toBe(false);
      } finally {
        clearableWrap.unmount();
      }
    });
  });

  describe('Slice 4: TextSearchPanel amber icon, clearable input, auto-focus, and two-stage Esc', () => {
    it('renders amber header icon, auto-focuses on mount/open, clears with retained focus, and uses two-stage Esc', async () => {
      const wrapper = mount(TextSearchPanel, {
        props: {
          open: true,
          query: '楼梯',
          loadingIndex: false,
          searching: false,
          indexError: null,
          results: [],
          activeResultIndex: -1,
          hasActiveDrawing: true,
        },
        attachTo: document.body,
      });

      try {
        await nextTick();

        // Header icon uses text-focus-accent
        const headerIcon = wrapper.get('#search-panel-title').element.parentElement?.querySelector('svg');
        expect(headerIcon).not.toBeNull();
        expect(headerIcon!.getAttribute('class')).toContain('text-focus-accent');

        // Auto-focused on initial mount with open=true
        const input = wrapper.get('[data-testid="search-input"]');
        expect(input.element.tagName).toBe('INPUT');
        expect(input.attributes('aria-label')).toBe('搜索图纸文字');
        expect(document.activeElement).toBe(input.element);

        // Clear button clears query and keeps focus in input
        const clearBtn = wrapper.get('[data-testid="search-input-clear"]');
        expect(clearBtn.attributes('aria-label')).toBe('清空搜索内容');
        expect(clearBtn.classes()).toContain('w-6');
        expect(clearBtn.classes()).toContain('h-6');
        await clearBtn.trigger('click');
        expect(wrapper.emitted('update:query')?.[0]).toEqual(['']);
        expect(document.activeElement).toBe(input.element);

        // Stage 1 Esc: when query is non-empty, clears query, stops propagation, does NOT close, keeps focus
        let windowEscFired = false;
        const onWinKey = (ev: KeyboardEvent) => {
          if (ev.key === 'Escape') windowEscFired = true;
        };
        window.addEventListener('keydown', onWinKey);
        try {
          const escEv1 = new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true });
          input.element.dispatchEvent(escEv1);
          await nextTick();
          expect(escEv1.defaultPrevented).toBe(true);
          expect(windowEscFired).toBe(false);
          expect(wrapper.emitted('update:query')?.[1]).toEqual(['']);
          expect(wrapper.emitted('close')).toBeUndefined();
          expect(document.activeElement).toBe(input.element);

          // Stage 2 Esc: when query is empty, emits close
          await wrapper.setProps({ query: '' });
          const escEv2 = new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true });
          input.element.dispatchEvent(escEv2);
          await nextTick();
          expect(wrapper.emitted('close')).toHaveLength(1);
        } finally {
          window.removeEventListener('keydown', onWinKey);
        }

        // suppressOpenFocus prevents auto-focus on false -> true transition
        await wrapper.setProps({ open: false, suppressOpenFocus: true });
        (document.activeElement as HTMLElement | null)?.blur?.();
        await wrapper.setProps({ open: true });
        await nextTick();
        expect(document.activeElement).not.toBe(wrapper.get('[data-testid="search-input"]').element);
      } finally {
        wrapper.unmount();
      }
    });
  });

  describe('Slice 5: BookmarkPanel create input auto-focus, clear, two-stage Esc, close reset, and deduplicated jump button', () => {
    function makeBookmark(overrides: Partial<BookmarkItem> = {}): BookmarkItem {
      return {
        bookmarkId: 'bm-1',
        docId: 'doc-1',
        layoutName: 'Model',
        title: '首层核心筒 1#',
        bboxWcs: [0, 0, 100, 100],
        authorName: '王校审',
        createdAtMs: 1_700_000_000_000,
        ...overrides,
      };
    }

    it('uses amber icon & py-2 bar, auto-focuses create input, supports clear + two-stage Esc + reset on close, and removes duplicate jump icon button', async () => {
      const bm = makeBookmark();
      const wrapper = mount(BookmarkPanel, {
        props: {
          open: true,
          bookmarks: [bm],
          canManageBookmarks: true,
        },
        attachTo: document.body,
      });

      try {
        await nextTick();

        // Header icon uses text-focus-accent
        const headerIcon = wrapper
          .get('#bookmark-panel-title')
          .element.parentElement?.querySelector('svg');
        expect(headerIcon).not.toBeNull();
        expect(headerIcon!.getAttribute('class')).toContain('text-focus-accent');

        // Auto-focused create input with preserved data-testid & aria-label
        const createInput = wrapper.get('[data-testid="bookmark-title-input"]');
        expect(createInput.element.tagName).toBe('INPUT');
        expect(createInput.attributes('aria-label')).toBe('书签名称');
        expect(createInput.attributes('placeholder')).toBe('输入书签名称');
        expect(document.activeElement).toBe(createInput.element);

        // Input bar padding aligned to py-2 (not py-2.5)
        const createBar = wrapper.get('[data-testid="btn-save-bookmark"]').element.parentElement!;
        expect(createBar.className).toContain('py-2');
        expect(createBar.className).not.toContain('py-2.5');

        // Duplicate jump icon button removed while row click + rename + delete remain
        expect(wrapper.find('[data-testid="btn-focus-bookmark-bm-1"]').exists()).toBe(false);
        expect(wrapper.find('[data-testid="bookmark-jump-bm-1"]').exists()).toBe(true);
        expect(wrapper.find('[data-testid="btn-rename-bookmark-bm-1"]').exists()).toBe(true);
        expect(wrapper.find('[data-testid="btn-delete-bookmark-bm-1"]').exists()).toBe(true);

        // Type text -> clear button appears and clears while retaining focus
        await createInput.setValue('屋顶机房');
        const clearBtn = wrapper.get('[data-testid="bookmark-title-clear"]');
        expect(clearBtn.attributes('aria-label')).toBe('清空书签名称');
        expect(clearBtn.classes()).toContain('w-6');
        expect(clearBtn.classes()).toContain('h-6');
        await clearBtn.trigger('click');
        expect((createInput.element as HTMLInputElement).value).toBe('');
        expect(document.activeElement).toBe(createInput.element);

        // Two-stage Esc on create input
        await createInput.setValue('未提交草稿');
        let windowEscFired = false;
        const onWinKey = (ev: KeyboardEvent) => {
          if (ev.key === 'Escape') windowEscFired = true;
        };
        window.addEventListener('keydown', onWinKey);
        try {
          const escEv1 = new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true });
          createInput.element.dispatchEvent(escEv1);
          await nextTick();
          expect(escEv1.defaultPrevented).toBe(true);
          expect(windowEscFired).toBe(false);
          expect((createInput.element as HTMLInputElement).value).toBe('');
          expect(wrapper.emitted('close')).toBeUndefined();
          expect(document.activeElement).toBe(createInput.element);

          const escEv2 = new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true });
          createInput.element.dispatchEvent(escEv2);
          await nextTick();
          expect(wrapper.emitted('close')).toHaveLength(1);
        } finally {
          window.removeEventListener('keydown', onWinKey);
        }

        // Closing panel resets uncommitted draft and reopening auto-focuses again
        await createInput.setValue('关闭前草稿');
        await wrapper.setProps({ open: false });
        await nextTick();
        await wrapper.setProps({ open: true });
        await nextTick();
        const reopenedInput = wrapper.get('[data-testid="bookmark-title-input"]');
        expect((reopenedInput.element as HTMLInputElement).value).toBe('');
        expect(document.activeElement).toBe(reopenedInput.element);

        // suppressOpenFocus suppresses auto-focus on reopen
        await wrapper.setProps({ open: false, suppressOpenFocus: true });
        (document.activeElement as HTMLElement | null)?.blur?.();
        await wrapper.setProps({ open: true });
        await nextTick();
        expect(document.activeElement).not.toBe(
          wrapper.get('[data-testid="bookmark-title-input"]').element,
        );
      } finally {
        wrapper.unmount();
      }
    });
  });

  describe('Slice 6: BookmarkPanel inline rename focus, select, Esc isolation, focus restoration, and close cancel', () => {
    it('auto-focuses and selects rename input, isolates Esc without closing panel, restores focus to rename button, and cancels rename when panel closes', async () => {
      const bm: BookmarkItem = {
        bookmarkId: 'bm-42',
        docId: 'doc-1',
        layoutName: 'Model',
        title: '主楼梯详图',
        bboxWcs: [0, 0, 100, 100],
        authorName: '李审图',
        createdAtMs: 1_700_000_000_000,
      };
      const wrapper = mount(BookmarkPanel, {
        props: {
          open: true,
          bookmarks: [bm],
          canManageBookmarks: true,
        },
        attachTo: document.body,
      });

      try {
        await nextTick();
        await wrapper.get('[data-testid="btn-rename-bookmark-bm-42"]').trigger('click');
        await nextTick();

        const renameInput = wrapper.get('[data-testid="bookmark-rename-input"]');
        const nativeRenameEl = renameInput.element as HTMLInputElement;
        expect(nativeRenameEl.tagName).toBe('INPUT');
        expect(renameInput.attributes('aria-label')).toBe('重命名书签');
        expect(renameInput.attributes('placeholder')).toBe('输入书签名称');
        expect(document.activeElement).toBe(nativeRenameEl);
        expect(nativeRenameEl.selectionStart).toBe(0);
        expect(nativeRenameEl.selectionEnd).toBe(bm.title.length);

        // Pressing Esc cancels rename, stops propagation, does NOT close panel, and restores focus to row's rename button
        let windowEscFired = false;
        const onWinKey = (ev: KeyboardEvent) => {
          if (ev.key === 'Escape') windowEscFired = true;
        };
        window.addEventListener('keydown', onWinKey);
        try {
          const escEv = new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true });
          nativeRenameEl.dispatchEvent(escEv);
          await nextTick();
          expect(escEv.defaultPrevented).toBe(true);
          expect(windowEscFired).toBe(false);
          expect(wrapper.emitted('close')).toBeUndefined();
          expect(wrapper.find('[data-testid="bookmark-rename-input"]').exists()).toBe(false);
          expect(document.activeElement).toBe(
            wrapper.get('[data-testid="btn-rename-bookmark-bm-42"]').element,
          );
        } finally {
          window.removeEventListener('keydown', onWinKey);
        }

        // Enter commits rename and restores focus to row's rename button
        await wrapper.get('[data-testid="btn-rename-bookmark-bm-42"]').trigger('click');
        await nextTick();
        const renameInput2 = wrapper.get('[data-testid="bookmark-rename-input"]');
        await renameInput2.setValue('屋顶楼梯详图');
        await renameInput2.trigger('keydown', { key: 'Enter' });
        await nextTick();
        expect(wrapper.emitted('rename')?.[0]).toEqual(['bm-42', '屋顶楼梯详图']);
        expect(wrapper.find('[data-testid="bookmark-rename-input"]').exists()).toBe(false);
        expect(document.activeElement).toBe(
          wrapper.get('[data-testid="btn-rename-bookmark-bm-42"]').element,
        );

        // Closing panel while renaming cancels inline rename cleanly
        await wrapper.get('[data-testid="btn-rename-bookmark-bm-42"]').trigger('click');
        await nextTick();
        expect(wrapper.find('[data-testid="bookmark-rename-input"]').exists()).toBe(true);
        await wrapper.setProps({ open: false });
        await nextTick();
        await wrapper.setProps({ open: true });
        await nextTick();
        expect(wrapper.find('[data-testid="bookmark-rename-input"]').exists()).toBe(false);
      } finally {
        wrapper.unmount();
      }
    });
  });

  describe('Slice 7: LayerPanel clearable Input with prefix, auto-focus, two-stage Esc, and close filter reset', () => {
    const sampleLayers: ViewerLayerState[] = [
      {
        layerId: 0,
        name: 'A-WALL',
        rgba: [255, 255, 255, 255],
        flags: 0,
        visible: true,
        frozen: false,
        locked: false,
        plottable: true,
        isAci7: true,
        defaultLwt01mm: 25,
        aciIndex: 7,
        runtimeVisible: true,
        primCount: 42,
      },
      {
        layerId: 1,
        name: 'A-DOOR',
        rgba: [255, 0, 0, 255],
        flags: 0,
        visible: true,
        frozen: false,
        locked: false,
        plottable: true,
        isAci7: false,
        defaultLwt01mm: 25,
        aciIndex: 1,
        runtimeVisible: true,
        primCount: 18,
      },
    ];

    it('uses unified clearable Input with prefix icon & 24x24 clear button, auto-focuses on open, handles two-stage Esc, and resets filterKeyword on close', async () => {
      const wrapper = mount(LayerPanel, {
        props: {
          open: true,
          layers: sampleLayers,
          theme: 'dark',
        },
        attachTo: document.body,
      });

      try {
        await nextTick();

        const filterInput = wrapper.get('[data-testid="layer-filter-input"]');
        expect(filterInput.element.tagName).toBe('INPUT');
        expect(filterInput.attributes('aria-label')).toBe('筛选图层');
        expect(filterInput.classes()).toContain('bg-surface-container');
        expect(filterInput.classes()).toContain('pl-7');
        expect(document.activeElement).toBe(filterInput.element);

        // Filter narrows rows, and 24x24 clear button clears filter & retains focus
        await filterInput.setValue('WALL');
        expect(wrapper.find('[data-testid="layer-row-A-WALL"]').exists()).toBe(true);
        expect(wrapper.find('[data-testid="layer-row-A-DOOR"]').exists()).toBe(false);

        const clearBtn = wrapper.get('[data-testid="layer-filter-clear"]');
        expect(clearBtn.attributes('aria-label')).toBe('清除图层筛选');
        expect(clearBtn.classes()).toContain('w-6');
        expect(clearBtn.classes()).toContain('h-6');
        await clearBtn.trigger('click');
        expect((filterInput.element as HTMLInputElement).value).toBe('');
        expect(wrapper.find('[data-testid="layer-row-A-DOOR"]').exists()).toBe(true);
        expect(document.activeElement).toBe(filterInput.element);

        // Two-stage Esc on filter input
        await filterInput.setValue('DOOR');
        expect(wrapper.find('[data-testid="layer-row-A-WALL"]').exists()).toBe(false);
        let windowEscFired = false;
        const onWinKey = (ev: KeyboardEvent) => {
          if (ev.key === 'Escape') windowEscFired = true;
        };
        window.addEventListener('keydown', onWinKey);
        try {
          const escEv1 = new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true });
          filterInput.element.dispatchEvent(escEv1);
          await nextTick();
          expect(escEv1.defaultPrevented).toBe(true);
          expect(windowEscFired).toBe(false);
          expect((filterInput.element as HTMLInputElement).value).toBe('');
          expect(wrapper.find('[data-testid="layer-row-A-WALL"]').exists()).toBe(true);
          expect(wrapper.emitted('close')).toBeUndefined();
          expect(document.activeElement).toBe(filterInput.element);

          const escEv2 = new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true });
          filterInput.element.dispatchEvent(escEv2);
          await nextTick();
          expect(wrapper.emitted('close')).toHaveLength(1);
        } finally {
          window.removeEventListener('keydown', onWinKey);
        }

        // Closing panel resets filterKeyword so reopening shows all layers unfiltered and auto-focused
        await filterInput.setValue('WALL');
        expect(wrapper.find('[data-testid="layer-row-A-DOOR"]').exists()).toBe(false);
        await wrapper.setProps({ open: false });
        await nextTick();
        await wrapper.setProps({ open: true });
        await nextTick();
        const reopenedInput = wrapper.get('[data-testid="layer-filter-input"]');
        expect((reopenedInput.element as HTMLInputElement).value).toBe('');
        expect(wrapper.find('[data-testid="layer-row-A-DOOR"]').exists()).toBe(true);
        expect(document.activeElement).toBe(reopenedInput.element);

        // suppressOpenFocus suppresses auto-focus on reopen
        await wrapper.setProps({ open: false, suppressOpenFocus: true });
        (document.activeElement as HTMLElement | null)?.blur?.();
        await wrapper.setProps({ open: true });
        await nextTick();
        expect(document.activeElement).not.toBe(
          wrapper.get('[data-testid="layer-filter-input"]').element,
        );
      } finally {
        wrapper.unmount();
      }
    });
  });
});
