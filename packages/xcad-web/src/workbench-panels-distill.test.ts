import { flushPromises, mount } from '@vue/test-utils';
import type { BookmarkItem, TextSearchMatch } from '@xcad/sdk';
import { describe, expect, it } from 'vitest';
import BookmarkPanel from './components/BookmarkPanel.vue';
import DisplaySettingsPanel from './components/DisplaySettingsPanel.vue';
import ReviewerIdentityCapsule from './components/ReviewerIdentityCapsule.vue';
import TextSearchPanel from './components/TextSearchPanel.vue';

function makeMatch(overrides: Partial<TextSearchMatch> = {}): TextSearchMatch {
  return {
    runIndex: 0,
    layerId: 1,
    viewportId: 0,
    entityRef: 101,
    text: '楼梯间平面索引 A-101',
    matchStartChar: 0,
    matchCharCount: 3,
    runBboxRte: [0, 0, 100, 20],
    charBoxes: [],
    ...overrides,
  };
}

describe('Workbench Panels Impeccable Distill & Typeset', () => {
  describe('Slice 1: TextSearchPanel.vue', () => {
    it('removes header count/prev/next actions, removes Aa toggle, simplifies placeholder, and collapses empty idle body into a compact 2-row card', async () => {
      const wrapper = mount(TextSearchPanel, {
        props: {
          open: true,
          query: '',
          loadingIndex: false,
          searching: false,
          indexError: null,
          results: [],
          activeResultIndex: -1,
          hasActiveDrawing: true,
        },
      });

      // Header keeps only left icon + title + right close button
      expect(wrapper.get('#search-panel-title').text()).toBe('搜索查找');
      expect(wrapper.find('[data-testid="search-close"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="search-count"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="search-prev"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="search-next"]').exists()).toBe(false);

      // Input fills row, removes Aa button, simplifies placeholder
      expect(wrapper.find('[data-testid="search-case-toggle"]').exists()).toBe(false);
      const input = wrapper.get('[data-testid="search-input"]');
      expect(input.attributes('placeholder')).toBe('搜索图纸文字');

      // Idle empty query with active drawing removes verbose hint, omits ScrollArea, and removes input bottom border
      expect(wrapper.text()).not.toContain('输入关键字即时检索中英文标注与说明');
      expect(wrapper.find('.xcad-scroller').exists()).toBe(false);
      const inputRow = input.element.parentElement!;
      expect(inputRow.className).not.toContain('border-b');

      // Keyboard Enter / Shift+Enter / Escape still emit nextResult / prevResult / close
      await input.trigger('keydown', { key: 'Enter' });
      expect(wrapper.emitted('nextResult')).toHaveLength(1);
      await input.trigger('keydown', { key: 'Enter', shiftKey: true });
      expect(wrapper.emitted('prevResult')).toHaveLength(1);
      await input.trigger('keydown', { key: 'Escape' });
      expect(wrapper.emitted('close')).toHaveLength(1);

      wrapper.unmount();
    });

    it('renders status states and match rows with font-sans typography (no font-mono on 定位 or #N)', async () => {
      const matches = [makeMatch(), makeMatch({ runIndex: 1, text: '楼梯间剖面' })];
      const wrapper = mount(TextSearchPanel, {
        props: {
          open: true,
          query: '楼梯间',
          caseSensitive: false,
          loadingIndex: false,
          searching: false,
          indexError: null,
          results: matches,
          activeResultIndex: 0,
          hasActiveDrawing: true,
          layerNamesById: { 1: 'A-ANNO-TEXT' },
        },
      });

      // Body divider and scroll area return when results exist
      const inputRow = wrapper.get('[data-testid="search-input"]').element.parentElement!;
      expect(inputRow.className).toContain('border-b');
      expect(wrapper.find('.xcad-scroller').exists()).toBe(true);
      expect(wrapper.find('[data-testid="search-results-list"]').exists()).toBe(true);

      // Impeccable typeset: 定位 & #1 use font-sans (never font-mono)
      const locate = wrapper.get('[data-testid="search-locate-0"]');
      expect(locate.text().trim()).toBe('定位');
      expect(locate.classes()).toContain('font-sans');
      expect(locate.classes()).not.toContain('font-mono');

      const row = wrapper.get('[data-testid="search-result-0"]');
      const indexSpan = row.findAll('span').find((s) => s.text().trim() === '#1');
      expect(indexSpan).toBeDefined();
      expect(indexSpan!.classes()).toContain('font-sans');
      expect(indexSpan!.classes()).toContain('tabular-nums');
      expect(indexSpan!.classes()).not.toContain('font-mono');

      // Empty search result, loading, error, and no-active-drawing states still render inside ScrollArea
      await wrapper.setProps({ results: [] });
      expect(wrapper.get('[data-testid="search-empty"]').text()).toContain('未找到匹配文字');

      await wrapper.setProps({ query: '', loadingIndex: true });
      expect(wrapper.find('[data-testid="search-loading"]').exists()).toBe(true);

      await wrapper.setProps({ loadingIndex: false, indexError: '索引失败' });
      expect(wrapper.get('[data-testid="search-error"]').text()).toContain('索引失败');

      await wrapper.setProps({ indexError: null, searching: true });
      expect(wrapper.text()).toContain('搜索中...');

      await wrapper.setProps({ searching: false, hasActiveDrawing: false });
      expect(wrapper.text()).toContain('请先打开图纸后再搜索文字');

      wrapper.unmount();
    });
  });

  describe('Slice 2: BookmarkPanel.vue', () => {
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

    it('removes header count badge, aligns icon tone, simplifies create bar & empty state, and deletes 当前布局 row', async () => {
      const wrapper = mount(BookmarkPanel, {
        props: {
          open: true,
          bookmarks: [],
        },
      });

      const titleEl = wrapper.get('#bookmark-panel-title');
      expect(titleEl.text()).toBe('书签管理');
      const headerLeft = titleEl.element.parentElement!;
      // No count badge sibling after h2
      expect(headerLeft.querySelectorAll('span').length).toBe(0);
      const headerIcon = headerLeft.querySelector('svg');
      expect(headerIcon).not.toBeNull();
      expect(headerIcon!.getAttribute('class')).toContain('text-foreground');

      // Input placeholder & create button copy/icon cleanup
      const input = wrapper.get('[data-testid="bookmark-title-input"]');
      expect(input.attributes('placeholder')).toBe('输入书签名称');
      const saveBtn = wrapper.get('[data-testid="btn-save-bookmark"]');
      expect(saveBtn.text().trim()).toBe('创建');
      expect(saveBtn.find('svg').exists()).toBe(false);
      expect(saveBtn.classes()).not.toContain('gap-1');

      // 当前布局 row completely removed
      expect(wrapper.text()).not.toContain('当前布局');

      // Empty state copy & typography
      const emptyState = wrapper.get('[data-testid="bookmark-empty-state"]');
      expect(emptyState.text().trim()).toBe('暂无书签');
      expect(emptyState.classes()).toContain('text-meta');
      expect(emptyState.classes()).toContain('py-5');
      expect(emptyState.classes()).not.toContain('text-control');

      // Creating bookmark emits create event
      await input.setValue('楼梯详图');
      await saveBtn.trigger('click');
      expect(wrapper.emitted('create')?.[0]).toEqual(['楼梯详图']);

      wrapper.unmount();
    });

    it('uses font-sans tabular-nums on bookmark title and subtitle without font-mono fallback mismatch', () => {
      const bm = makeBookmark();
      const wrapper = mount(BookmarkPanel, {
        props: {
          open: true,
          bookmarks: [bm],
          activeLayoutName: 'Model',
        },
      });

      expect(wrapper.text()).not.toContain('当前布局');
      const jumpBtn = wrapper.get('[data-testid="bookmark-jump-bm-1"]');
      const spans = jumpBtn.findAll('span');
      expect(spans).toHaveLength(2);

      const titleSpan = spans[0]!;
      expect(titleSpan.text().trim()).toBe('首层核心筒 1#');
      expect(titleSpan.classes()).toContain('font-sans');
      expect(titleSpan.classes()).toContain('text-control');
      expect(titleSpan.classes()).toContain('font-medium');
      expect(titleSpan.classes()).toContain('tabular-nums');
      expect(titleSpan.classes()).not.toContain('font-mono');

      const metaSpan = spans[1]!;
      expect(metaSpan.text().trim()).toBe('Model · 王校审');
      expect(metaSpan.classes()).toContain('font-sans');
      expect(metaSpan.classes()).toContain('text-meta');
      expect(metaSpan.classes()).toContain('text-text-secondary');
      expect(metaSpan.classes()).toContain('tabular-nums');
      expect(metaSpan.classes()).not.toContain('font-mono');

      wrapper.unmount();
    });
  });

  describe('Slice 3: DisplaySettingsPanel.vue', () => {
    it('removes diagnostics disclosure in full mode, makes diagnostic props optional, and unifies numeric readouts to font-sans tabular-nums', () => {
      const wrapper = mount(DisplaySettingsPanel, {
        props: {
          open: true,
          mode: 'full',
          themePreference: 'dark',
          resolvedTheme: 'dark',
          showLineweight: true,
          lineweightScale: 1.0,
          viewRotationDeg: 0,
          watermarkEnabled: true,
          watermarkOpacity: 0.16,
          watermarkAngleDeg: -28,
        },
      });

      // Diagnostics block completely removed
      expect(wrapper.find('[data-testid="diagnostics-disclosure"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="diagnostics-toggle"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="diagnostics-section"]').exists()).toBe(false);
      expect(wrapper.text()).not.toContain('系统诊断与引擎状态');

      // Core display controls remain intact
      expect(wrapper.find('[data-testid="toggle-lineweight"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="toggle-watermark"]').exists()).toBe(true);

      // Numeric readouts (1.0x, 0°, 16%, -28°) use font-sans tabular-nums (no font-mono)
      const lineweightReadout = wrapper.get('[data-testid="lineweight-scale-readout"]');
      expect(lineweightReadout.text().trim()).toBe('1.0x');
      expect(lineweightReadout.classes()).toContain('font-sans');
      expect(lineweightReadout.classes()).toContain('tabular-nums');
      expect(lineweightReadout.classes()).not.toContain('font-mono');

      const rotationReadout = wrapper.findAll('span').find((s) => s.text().trim() === '0°');
      expect(rotationReadout).toBeDefined();
      expect(rotationReadout!.classes()).toContain('font-sans');
      expect(rotationReadout!.classes()).toContain('tabular-nums');
      expect(rotationReadout!.classes()).not.toContain('font-mono');

      const opacityReadout = wrapper.get('[data-testid="watermark-opacity-readout"]');
      expect(opacityReadout.text().trim()).toBe('16%');
      expect(opacityReadout.classes()).toContain('font-sans');
      expect(opacityReadout.classes()).toContain('tabular-nums');
      expect(opacityReadout.classes()).not.toContain('font-mono');

      const angleReadout = wrapper.get('[data-testid="watermark-angle-readout"]');
      expect(angleReadout.text().trim()).toBe('-28°');
      expect(angleReadout.classes()).toContain('font-sans');
      expect(angleReadout.classes()).toContain('tabular-nums');
      expect(angleReadout.classes()).not.toContain('font-mono');

      wrapper.unmount();
    });
  });

  describe('Slice 4: ReviewerIdentityCapsule.vue', () => {
    it('distills Open mode popover: single-line centered roles without descriptions, removes session ID with justify-end footer, renames CTA to 应用, and uses font-sans tabular-nums badge', async () => {
      const wrapper = mount(ReviewerIdentityCapsule, {
        props: {
          authMode: 'open',
          userName: '王校审',
          userRole: 'reviewer',
          userSub: 'open-reviewer',
          peerCount: 0,
          connectionState: 'connected',
        },
        attachTo: document.body,
      });

      await wrapper.get('[data-testid="btn-reviewer-identity"]').trigger('click');
      await flushPromises();

      const popover = wrapper.get('[data-testid="reviewer-identity-popover"]');

      // Badge uses font-sans tabular-nums (never font-mono)
      const badge = popover.get('[data-testid="reviewer-connection-badge"]');
      expect(badge.text().trim()).toBe('1 在线');
      expect(badge.classes()).toContain('font-sans');
      expect(badge.classes()).toContain('tabular-nums');
      expect(badge.classes()).not.toContain('font-mono');

      // Role descriptions completely removed; radio buttons single-line vertically centered
      expect(popover.text()).not.toContain('提出批注、复核关闭、驳回重开与清空');
      expect(popover.text()).not.toContain('回复处理、标记已改与编辑本人批注');
      expect(popover.text()).not.toContain('完整校审与管理权限');
      expect(popover.text()).not.toContain('仅可浏览图纸与批注列表');

      const reviewerRadio = popover.get('[data-testid="identity-role-reviewer"]');
      expect(reviewerRadio.text().trim()).toBe('校审人');
      expect(reviewerRadio.classes()).toContain('items-center');
      expect(reviewerRadio.classes()).not.toContain('items-start');
      const checkSvg = reviewerRadio.find('svg');
      expect(checkSvg.exists()).toBe(true);
      expect(checkSvg.classes()).not.toContain('mt-0.5');

      // Session ID removed in Open mode; footer right-aligned with justify-end; CTA renamed to 应用
      expect(popover.find('[data-testid="reviewer-session-id"]').exists()).toBe(false);
      expect(popover.text()).not.toContain('open-reviewer');
      const applyBtn = popover.get('[data-testid="btn-apply-identity"]');
      expect(applyBtn.text().trim()).toBe('应用');
      expect(applyBtn.element.parentElement?.className).toContain('justify-end');

      await popover.get('[data-testid="identity-name-input"]').setValue('赵设计');
      await popover.get('[data-testid="identity-role-designer"]').trigger('click');
      await applyBtn.trigger('click');
      expect(wrapper.emitted('updateIdentity')?.[0]).toEqual([
        { userName: '赵设计', userRole: 'designer' },
      ]);

      wrapper.unmount();
    });

    it('uses font-sans tabular-nums on Bearer mode connection badge while retaining locked card metadata', async () => {
      const wrapper = mount(ReviewerIdentityCapsule, {
        props: {
          authMode: 'bearer',
          userName: '张总工',
          userRole: 'admin',
          userSub: 'sso-user-99',
          peerCount: 2,
          connectionState: 'connected',
        },
        attachTo: document.body,
      });

      await wrapper.get('[data-testid="reviewer-identity-locked"]').trigger('click');
      await flushPromises();

      const popover = wrapper.get('[data-testid="reviewer-identity-popover"]');
      const badge = popover.get('[data-testid="reviewer-connection-badge"]');
      expect(badge.text().trim()).toBe('3 在线');
      expect(badge.classes()).toContain('font-sans');
      expect(badge.classes()).toContain('tabular-nums');
      expect(badge.classes()).not.toContain('font-mono');

      expect(popover.get('[data-testid="reviewer-session-id"]').text().trim()).toBe('sso-user-99');
      expect(popover.text()).toContain('已签名锁定');

      await wrapper.setProps({ connectionState: 'reconnecting' });
      expect(badge.text().trim()).toBe('重连中…');
      await wrapper.setProps({ connectionState: 'disconnected' });
      expect(badge.text().trim()).toBe('未连接');

      wrapper.unmount();
    });
  });
});
