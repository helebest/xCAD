import { flushPromises, mount } from '@vue/test-utils';
import { XCadClient, type LayoutDto, type RevisionSummaryDto } from '@xcad/sdk';
import { afterEach, describe, expect, it, vi } from 'vitest';
import App from './App.vue';
import AppTopbar from './components/AppTopbar.vue';
import CompareSubToolbar from './components/CompareSubToolbar.vue';
import DrawingLibraryView from './components/DrawingLibraryView.vue';
import GridOverviewPanel from './components/GridOverviewPanel.vue';
import MarkupListPanel from './components/MarkupListPanel.vue';
import MarkupToolSubPanel from './components/MarkupToolSubPanel.vue';
import MeasureLedgerPanel from './components/MeasureLedgerPanel.vue';
import ReviewerIdentityCapsule from './components/ReviewerIdentityCapsule.vue';
import RevisionHistoryPopover from './components/RevisionHistoryPopover.vue';
import { SnapshotBlobLruCache } from './snapshot-blob-cache';
import { Button } from './components/ui/button';

const baseIdentityProps = {
  authMode: 'open' as const,
  userName: '张工',
  userRole: 'reviewer' as const,
  userSub: 'user-zhang',
  peerCount: 0,
  connectionState: 'connected' as const,
};

function makeLayouts(names: string[]): LayoutDto[] {
  return names.map((name, idx) => ({
    layoutId: `lay-${idx}`,
    layoutIndex: idx,
    name,
    isPaper: idx > 0,
    primCount: 100 - idx * 10,
    xcfRawLen: 512,
    xcfStoredLen: 256,
    etag: `e-${idx}`,
    xcfUrl: `/api/v1/drawings/d1/layouts/lay-${idx}/xcf`,
  }));
}

describe('Topbar Stitch Alignment & Impeccable Critique Fixes', () => {
  afterEach(() => {
    document.documentElement.style.removeProperty('--xcad-topbar-offset');
    vi.restoreAllMocks();
  });

  describe('Slice 1 — Pure Neutral Polarity & Stitch h-12 3-Zone Topbar', () => {
    it('supports pure neutral activeTone on Button ghost and outline variants without amber or inverted accent fills', () => {
      const ghostNeutral = mount(Button, {
        props: { variant: 'ghost', activeTone: 'neutral', pressed: true },
        slots: { default: '审阅台' },
      });
      const ghostClasses = ghostNeutral.classes().join(' ');
      expect(ghostClasses).toContain('aria-[pressed=true]:bg-surface-container');
      expect(ghostClasses).toContain('aria-[selected=true]:bg-surface-container');
      expect(ghostClasses).toContain('aria-[pressed=true]:text-foreground');
      expect(ghostClasses).toContain('aria-[pressed=true]:font-medium');
      expect(ghostClasses).not.toContain('bg-accent');
      expect(ghostClasses).not.toContain('bg-focus-accent-surface');
      ghostNeutral.unmount();

      const outlineNeutral = mount(Button, {
        props: { variant: 'outline', activeTone: 'neutral', pressed: true },
        slots: { default: '图层' },
      });
      const outlineClasses = outlineNeutral.classes().join(' ');
      expect(outlineClasses).toContain('border-border');
      expect(outlineClasses).toContain('bg-surface');
      expect(outlineClasses).toContain('text-text-secondary');
      expect(outlineClasses).toContain('hover:bg-surface-container');
      expect(outlineClasses).toContain('hover:text-foreground');
      expect(outlineClasses).toContain('aria-[pressed=true]:border-outline');
      expect(outlineClasses).toContain('aria-[pressed=true]:bg-surface-container');
      expect(outlineClasses).toContain('aria-[pressed=true]:text-foreground');
      expect(outlineClasses).toContain('aria-[pressed=true]:font-medium');
      expect(outlineClasses).not.toContain('bg-accent');
      expect(outlineClasses).not.toContain('bg-focus-accent-surface');
      outlineNeutral.unmount();

      // Default accent tone remains intact for legacy outline/capsule callers
      const outlineAccent = mount(Button, {
        props: { variant: 'outline', pressed: true },
        slots: { default: '默认' },
      });
      expect(outlineAccent.classes().join(' ')).toContain('aria-[pressed=true]:bg-accent');
      outlineAccent.unmount();

      const capsuleAccent = mount(Button, {
        props: { variant: 'capsule', pressed: true },
        slots: { default: '胶囊' },
      });
      expect(capsuleAccent.classes().join(' ')).toContain('aria-[pressed=true]:bg-accent');
      capsuleAccent.unmount();
    });

    it('renders sticky h-12 full-bleed header, writes rect.bottom + 12px offset, clickable home logo, nav aria-current, and background drawing indicator', async () => {
      vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue({
        top: 0,
        left: 0,
        right: 1440,
        bottom: 48,
        width: 1440,
        height: 48,
        x: 0,
        y: 0,
        toJSON: () => ({}),
      });

      const wrapper = mount(AppTopbar, {
        props: {
          ...baseIdentityProps,
          activeView: 'workbench',
          activeDrawingTitle: 'floorplan-main.dwg',
          activeDrawingRevNo: 2,
          layouts: makeLayouts(['Model', '首层平面']),
          activeLayoutId: 'lay-0',
          visibleLayerCount: 6,
          totalLayerCount: 10,
          layerPanelOpen: true,
        },
        attachTo: document.body,
      });

      const header = wrapper.get('[data-testid="app-topbar"]');
      const headerClasses = header.classes();
      expect(headerClasses).toContain('fixed');
      expect(headerClasses).toContain('top-0');
      expect(headerClasses).toContain('inset-x-0');
      expect(headerClasses).toContain('z-40');
      expect(headerClasses).toContain('min-h-12');
      expect(headerClasses).toContain('bg-surface-elevated');
      expect(headerClasses).toContain('backdrop-blur-md');
      expect(headerClasses).toContain('border-b');
      expect(headerClasses).toContain('border-border');
      expect(headerClasses).not.toContain('top-3');
      expect(headerClasses).not.toContain('pointer-events-none');

      // Offset written as Math.ceil(rect.bottom + 12)px = 60px
      expect(document.documentElement.style.getPropertyValue('--xcad-topbar-offset')).toBe('60px');

      // Left zone: clickable home logo + <nav aria-label="主导航"> with aria-current="page"
      const homeBtn = wrapper.get('[data-testid="btn-topbar-home"]');
      expect(homeBtn.attributes('aria-label')).toBe('返回图纸库');
      await homeBtn.trigger('click');
      expect(wrapper.emitted('update:activeView')?.[0]).toEqual(['library']);

      const nav = wrapper.get('nav[aria-label="主导航"]');
      const libTab = nav.get('[data-testid="nav-tab-library"]');
      const wbTab = nav.get('[data-testid="nav-tab-workbench"]');
      expect(wbTab.attributes('aria-current')).toBe('page');
      expect(wbTab.attributes('aria-pressed')).toBe('true');
      expect(libTab.attributes('aria-current')).toBeUndefined();
      expect(wbTab.classes().join(' ')).toContain('bg-surface-container');
      expect(wbTab.classes().join(' ')).not.toContain('bg-accent');

      // Horizontal keyboard traversal inside <nav aria-label="主导航"> (ArrowRight/ArrowLeft/Home/End)
      (libTab.element as HTMLElement).focus();
      expect(document.activeElement).toBe(libTab.element);
      await libTab.trigger('keydown', { key: 'ArrowRight' });
      expect(document.activeElement).toBe(wbTab.element);
      await wbTab.trigger('keydown', { key: 'ArrowLeft' });
      expect(document.activeElement).toBe(libTab.element);
      await libTab.trigger('keydown', { key: 'End' });
      expect(document.activeElement).toBe(wbTab.element);
      await wbTab.trigger('keydown', { key: 'Home' });
      expect(document.activeElement).toBe(libTab.element);

      // Right zone: FloatingToolbar (capsule=false) with pure neutral outline actions + Tooltip
      const rightToolbar = wrapper.get('[role="toolbar"][aria-label="审阅台顶栏工具"]');
      expect(rightToolbar.classes()).not.toContain('shadow-capsule');
      expect(rightToolbar.find('[role="separator"]').exists()).toBe(true);

      const layerBtn = rightToolbar.get('[data-testid="btn-layer-manager"]');
      const layerBtnClasses = layerBtn.classes().join(' ');
      expect(layerBtnClasses).toContain('aria-[pressed=true]:bg-surface-container');
      expect(layerBtnClasses).toContain('aria-[pressed=true]:border-outline');
      expect(layerBtnClasses).not.toContain('bg-accent');
      expect(layerBtnClasses).not.toContain('shadow-capsule');

      const countBadge = layerBtn.get('[data-testid="layer-count-badge"]');
      expect(countBadge.classes()).toContain('text-control');
      expect(countBadge.classes()).toContain('leading-none');
      expect(countBadge.classes()).toContain('text-current');
      expect(countBadge.classes()).toContain('opacity-80');

      // Right zone: NO visual <Tooltip> or native title attributes (keep aria-label for screen readers)
      for (const id of [
        'btn-layer-manager',
        'btn-compare-drawings',
        'btn-export-print',
        'btn-display-settings',
      ]) {
        const btn = rightToolbar.get(`[data-testid="${id}"]`);
        expect(btn.attributes('title')).toBeUndefined();
        expect(btn.attributes('aria-label')).toBeTruthy();
        await btn.trigger('focus');
      }
      expect(wrapper.find('[role="tooltip"]').exists()).toBe(false);

      // Left zone: NO visual <Tooltip> or native title attributes (keep aria-label)
      expect(homeBtn.attributes('title')).toBeUndefined();
      expect(libTab.attributes('title')).toBeUndefined();
      expect(wbTab.attributes('title')).toBeUndefined();
      await homeBtn.trigger('focus');
      expect(wrapper.find('[role="tooltip"]').exists()).toBe(false);

      // Switch to library view with active background drawing -> shows ready dot & screen-reader aria-label, no visual tooltip + sole primary CTA
      await wrapper.setProps({ activeView: 'library' });
      expect(libTab.attributes('aria-current')).toBe('page');
      expect(wbTab.attributes('aria-current')).toBeUndefined();
      expect(wbTab.find('[data-testid="workbench-ready-dot"]').exists()).toBe(true);
      expect(wbTab.attributes('aria-label')).toContain('floorplan-main.dwg');
      await wbTab.trigger('focus');
      expect(wrapper.find('[role="tooltip"]').exists()).toBe(false);

      const addBtn = wrapper.get('[data-testid="btn-add-drawing"]');
      expect(addBtn.classes().join(' ')).toContain('bg-accent');
      expect(addBtn.classes()).not.toContain('shadow-capsule');

      wrapper.unmount();
    });

    it('renders layout switcher as ARIA tablist with roving tabindex, keyboard navigation, and conditional overflow scroll buttons', async () => {
      const layouts = makeLayouts(['Model', '首层平面', '二层平面', '屋顶平面']);
      const wrapper = mount(AppTopbar, {
        props: {
          ...baseIdentityProps,
          activeView: 'workbench',
          activeDrawingTitle: 'multi-sheet.dwg',
          activeDrawingRevNo: 1,
          layouts,
          activeLayoutId: 'lay-0',
        },
        attachTo: document.body,
      });

      const switcher = wrapper.get('[data-testid="layout-switcher"]');
      expect(switcher.classes()).toContain('min-w-0');
      expect(switcher.classes()).toContain('shrink');
      expect(switcher.classes()).toContain('bg-surface-dim');
      expect(switcher.classes()).toContain('border-border');
      expect(switcher.classes()).toContain('rounded-md');

      const tablist = switcher.get('[role="tablist"][aria-label="模型与布局切换"]');
      const tabs = tablist.findAll('[role="tab"]');
      expect(tabs).toHaveLength(4);
      expect(tabs[0]!.attributes('aria-selected')).toBe('true');
      expect(tabs[0]!.attributes('tabindex')).toBe('0');
      expect(tabs[1]!.attributes('aria-selected')).toBe('false');
      expect(tabs[1]!.attributes('tabindex')).toBe('-1');
      expect(tabs[0]!.classes().join(' ')).not.toContain('bg-accent');

      // Keyboard navigation: ArrowRight -> lay-1, End -> lay-3, Home -> lay-0, ArrowLeft -> lay-3
      await tabs[0]!.trigger('keydown', { key: 'ArrowRight' });
      expect(wrapper.emitted('selectLayout')?.[0]?.[0]).toEqual(layouts[1]);

      await tabs[0]!.trigger('keydown', { key: 'End' });
      expect(wrapper.emitted('selectLayout')?.[1]?.[0]).toEqual(layouts[3]);

      await tabs[3]!.trigger('keydown', { key: 'Home' });
      expect(wrapper.emitted('selectLayout')?.[2]?.[0]).toEqual(layouts[0]);

      await tabs[0]!.trigger('keydown', { key: 'ArrowLeft' });
      expect(wrapper.emitted('selectLayout')?.[3]?.[0]).toEqual(layouts[3]);

      // Without overflow, scroll buttons are hidden
      expect(wrapper.find('[data-testid="layout-scroll-prev"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="layout-scroll-next"]').exists()).toBe(false);

      // Simulate horizontal overflow -> scroll buttons appear and scroll the tablist
      const tablistEl = tablist.element as HTMLElement;
      Object.defineProperty(tablistEl, 'clientWidth', { value: 180, configurable: true });
      Object.defineProperty(tablistEl, 'scrollWidth', { value: 420, configurable: true });
      Object.defineProperty(tablistEl, 'scrollLeft', { value: 0, writable: true, configurable: true });
      const scrollBySpy = vi.fn(({ left }: { left?: number }) => {
        tablistEl.scrollLeft += left ?? 0;
        tablistEl.dispatchEvent(new Event('scroll'));
      });
      tablistEl.scrollBy = scrollBySpy as unknown as HTMLElement['scrollBy'];

      window.dispatchEvent(new Event('resize'));
      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="layout-scroll-prev"]').exists()).toBe(true);
        expect(wrapper.find('[data-testid="layout-scroll-next"]').exists()).toBe(true);
      });

      const prevBtn = wrapper.get('[data-testid="layout-scroll-prev"]');
      const nextBtn = wrapper.get('[data-testid="layout-scroll-next"]');
      expect(prevBtn.attributes('disabled')).toBeDefined();
      expect(nextBtn.attributes('disabled')).toBeUndefined();

      await nextBtn.trigger('click');
      expect(scrollBySpy).toHaveBeenCalled();
      expect(tablistEl.scrollLeft).toBeGreaterThan(0);

      wrapper.unmount();
    });

    it('translates vertical mouse wheel into horizontal scroll on overflowing layout tablist, normalizes deltaMode, updates overflow buttons, and skips non-overflowing or horizontal-dominant wheel events', async () => {
      const layouts = makeLayouts(
        Array.from({ length: 18 }, (_, i) => (i === 0 ? 'Model' : `Sheet-${String(i).padStart(2, '0')}`)),
      );
      const wrapper = mount(AppTopbar, {
        props: {
          ...baseIdentityProps,
          activeView: 'workbench',
          activeDrawingTitle: 'many-layouts.dxf',
          activeDrawingRevNo: 1,
          layouts,
          activeLayoutId: 'lay-0',
        },
        attachTo: document.body,
      });

      const tablist = wrapper.get('[data-testid="layout-switcher"] [role="tablist"]');
      const tablistEl = tablist.element as HTMLElement;

      // 1. Non-overflowing tablist MUST NOT intercept vertical wheel events.
      Object.defineProperty(tablistEl, 'clientWidth', { value: 400, configurable: true });
      Object.defineProperty(tablistEl, 'scrollWidth', { value: 300, configurable: true });
      Object.defineProperty(tablistEl, 'scrollLeft', { value: 0, writable: true, configurable: true });
      window.dispatchEvent(new Event('resize'));
      await flushPromises();

      const nonOverflowEv = new WheelEvent('wheel', {
        deltaY: 120,
        deltaX: 0,
        deltaMode: 0,
        cancelable: true,
      });
      tablistEl.dispatchEvent(nonOverflowEv);
      expect(nonOverflowEv.defaultPrevented).toBe(false);
      expect(tablistEl.scrollLeft).toBe(0);

      // 2. Overflowing tablist: pixel / line / page vertical wheel scrolls horizontally & updates prev/next buttons.
      Object.defineProperty(tablistEl, 'clientWidth', { value: 180, configurable: true });
      Object.defineProperty(tablistEl, 'scrollWidth', { value: 900, configurable: true });
      window.dispatchEvent(new Event('resize'));
      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="layout-scroll-prev"]').exists()).toBe(true);
        expect(wrapper.find('[data-testid="layout-scroll-next"]').exists()).toBe(true);
      });

      const prevBtn = wrapper.get('[data-testid="layout-scroll-prev"]');
      const nextBtn = wrapper.get('[data-testid="layout-scroll-next"]');
      expect(prevBtn.attributes('disabled')).toBeDefined();
      expect(nextBtn.attributes('disabled')).toBeUndefined();

      // Pixel mode (deltaMode = 0)
      const pixelWheel = new WheelEvent('wheel', {
        deltaY: 120,
        deltaX: 0,
        deltaMode: 0,
        cancelable: true,
      });
      tablistEl.dispatchEvent(pixelWheel);
      await flushPromises();
      expect(pixelWheel.defaultPrevented).toBe(true);
      expect(tablistEl.scrollLeft).toBe(120);
      expect(prevBtn.attributes('disabled')).toBeUndefined();
      expect(nextBtn.attributes('disabled')).toBeUndefined();

      // Horizontal-dominant wheel (|deltaX| >= |deltaY|) MUST NOT be intercepted.
      const horizWheel = new WheelEvent('wheel', {
        deltaY: 12,
        deltaX: 60,
        deltaMode: 0,
        cancelable: true,
      });
      tablistEl.dispatchEvent(horizWheel);
      expect(horizWheel.defaultPrevented).toBe(false);
      expect(tablistEl.scrollLeft).toBe(120);

      // Modifier-held wheel (Ctrl/Meta pinch zoom, Alt) MUST NOT be intercepted.
      for (const modKey of ['ctrlKey', 'metaKey', 'altKey'] as const) {
        const modWheel = new WheelEvent('wheel', {
          deltaY: 120,
          deltaX: 0,
          deltaMode: 0,
          cancelable: true,
          [modKey]: true,
        });
        // happy-dom WheelEvent omits MouseEventInit modifier fields unless defined on the instance.
        if (!modWheel[modKey]) {
          Object.defineProperty(modWheel, modKey, { value: true, configurable: true });
        }
        expect(modWheel[modKey]).toBe(true);
        tablistEl.dispatchEvent(modWheel);
        expect(modWheel.defaultPrevented).toBe(false);
        expect(tablistEl.scrollLeft).toBe(120);
      }

      // Line mode (deltaMode = 1 -> 16px per line)
      const lineWheel = new WheelEvent('wheel', {
        deltaY: 3,
        deltaX: 0,
        deltaMode: 1,
        cancelable: true,
      });
      tablistEl.dispatchEvent(lineWheel);
      await flushPromises();
      expect(lineWheel.defaultPrevented).toBe(true);
      expect(tablistEl.scrollLeft).toBe(168);

      // Page mode (deltaMode = 2 -> clientWidth per page)
      const pageWheel = new WheelEvent('wheel', {
        deltaY: 1,
        deltaX: 0,
        deltaMode: 2,
        cancelable: true,
      });
      tablistEl.dispatchEvent(pageWheel);
      await flushPromises();
      expect(pageWheel.defaultPrevented).toBe(true);
      expect(tablistEl.scrollLeft).toBe(348);

      // Clamp to right edge -> disables next button
      const endWheel = new WheelEvent('wheel', {
        deltaY: 1000,
        deltaX: 0,
        deltaMode: 0,
        cancelable: true,
      });
      tablistEl.dispatchEvent(endWheel);
      await flushPromises();
      expect(endWheel.defaultPrevented).toBe(true);
      expect(tablistEl.scrollLeft).toBe(720);
      expect(prevBtn.attributes('disabled')).toBeUndefined();
      expect(nextBtn.attributes('disabled')).toBeDefined();

      // Clamp back to start -> disables prev button & re-enables next button
      const startWheel = new WheelEvent('wheel', {
        deltaY: -1000,
        deltaX: 0,
        deltaMode: 0,
        cancelable: true,
      });
      tablistEl.dispatchEvent(startWheel);
      await flushPromises();
      expect(startWheel.defaultPrevented).toBe(true);
      expect(tablistEl.scrollLeft).toBe(0);
      expect(prevBtn.attributes('disabled')).toBeDefined();
      expect(nextBtn.attributes('disabled')).toBeUndefined();

      wrapper.unmount();
    });
  });

  describe('Slice 2 — Long CAD Filename Dual-Span Middle Ellipsis', () => {
    it('splits filenames > 22 chars into head (truncate min-w-0) + 10-char tail (shrink-0), preserves exact .text(), applies responsive width budget, and mounts multi-line Tooltip', async () => {
      const longTitle = '示例园区一号楼北翼首层总图校审参考文件_复核版_A-102.dwg';
      const wrapper = mount(AppTopbar, {
        props: {
          ...baseIdentityProps,
          activeView: 'workbench',
          activeDrawingTitle: longTitle,
          activeDrawingRevNo: 4,
          layouts: makeLayouts(['Model']),
          activeLayoutId: 'lay-0',
        },
        attachTo: document.body,
      });

      const info = wrapper.get('[data-testid="active-drawing-info"]');
      const infoClasses = info.classes();
      expect(infoClasses).toContain('gap-2');
      expect(infoClasses).toContain('min-w-[72px]');
      expect(infoClasses).toContain('xl:min-w-[120px]');
      expect(infoClasses).toContain('max-w-[240px]');
      expect(infoClasses).toContain('lg:max-w-[340px]');
      expect(infoClasses).toContain('xl:max-w-[460px]');
      expect(infoClasses).toContain('2xl:max-w-[580px]');

      const titleEl = wrapper.get('[data-testid="active-drawing-title"]');
      // Exact DOM textContent preserved with zero extra whitespace and NO native title (prevents dual tooltip)
      expect(titleEl.text()).toBe(longTitle);
      expect(titleEl.attributes('title')).toBeUndefined();
      expect(titleEl.classes()).toContain('text-control');
      expect(titleEl.classes()).toContain('leading-none');

      const spans = titleEl.findAll('span');
      expect(spans).toHaveLength(2);
      expect(spans[0]!.classes()).toContain('truncate');
      expect(spans[0]!.classes()).toContain('min-w-0');
      expect(spans[0]!.classes()).toContain('leading-[20px]');
      expect(spans[1]!.classes()).toContain('shrink-0');
      expect(spans[1]!.classes()).toContain('leading-[20px]');
      expect(spans[1]!.classes()).toContain('pr-px');
      expect(spans[1]!.text()).toBe('_A-102.dwg');
      expect(spans[0]!.text() + spans[1]!.text()).toBe(longTitle);

      // When NOT truncated (scrollWidth <= clientWidth), focusing does NOT open a redundant tooltip
      await titleEl.trigger('focus');
      await flushPromises();
      expect(wrapper.find('[role="tooltip"]').exists()).toBe(false);

      // When genuinely truncated (head span scrollWidth > clientWidth), focusing opens single custom multi-line Tooltip
      const headEl = spans[0]!.element as HTMLElement;
      Object.defineProperty(headEl, 'clientWidth', { value: 110, configurable: true });
      Object.defineProperty(headEl, 'scrollWidth', { value: 320, configurable: true });
      window.dispatchEvent(new Event('resize'));
      await flushPromises();

      await titleEl.trigger('blur');
      await titleEl.trigger('focus');
      await vi.waitFor(() => {
        const tooltipContent = wrapper.find('[role="tooltip"]');
        expect(tooltipContent.exists()).toBe(true);
        expect(tooltipContent.text()).toContain(longTitle);
      });

      // Short filename (<= 22 chars) renders single span without splitting and preserves descender clearance + pr-px
      await wrapper.setProps({ activeDrawingTitle: 'floorplan-main.dwg' });
      const shortTitleEl = wrapper.get('[data-testid="active-drawing-title"]');
      expect(shortTitleEl.text()).toBe('floorplan-main.dwg');
      const shortSpans = shortTitleEl.findAll('span');
      expect(shortSpans).toHaveLength(1);
      expect(shortSpans[0]!.classes()).toContain('leading-[20px]');
      expect(shortSpans[0]!.classes()).toContain('pr-px');

      wrapper.unmount();
    });
  });

  describe('Slice 3 — RevisionHistoryPopover & ReviewerIdentityCapsule', () => {
    it('renders RevisionHistoryPopover compact trigger with >=28px height, surface-container border, V# mono, dropdown chevron, and descriptive title', () => {
      const revisions: RevisionSummaryDto[] = [
        {
          docId: 'doc-1',
          revId: 'rev-2',
          revNo: 2,
          sourceSha256: 'abc2',
          sourceFormat: 'dwg',
          status: 'ready',
          createdAtMs: 2000,
        },
        {
          docId: 'doc-1',
          revId: 'rev-1',
          revNo: 1,
          sourceSha256: 'abc1',
          sourceFormat: 'dwg',
          status: 'ready',
          createdAtMs: 1000,
        },
      ];

      const wrapper = mount(RevisionHistoryPopover, {
        props: {
          open: false,
          revisions,
          activeRevId: 'rev-2',
          activeRevNo: 2,
          canWrite: true,
          compact: true,
        },
      });

      const trigger = wrapper.get('[data-testid="btn-revision-history"]');
      const classes = trigger.classes();
      expect(classes).toContain('min-h-7');
      expect(classes).toContain('border');
      expect(classes).toContain('border-border');
      expect(classes).toContain('bg-surface-container');
      expect(classes).toContain('text-foreground');
      expect(classes).toContain('hover:bg-surface-hover');
      expect(classes).toContain('leading-none');
      // No native title attribute (prevents native tooltip clutter; keeps aria-label)
      expect(trigger.attributes('title')).toBeUndefined();
      expect(trigger.attributes('aria-label')).toBe('图纸历史版本');

      const badge = trigger.get('[data-testid="active-revision-badge"]');
      expect(badge.text()).toBe('V2');
      expect(badge.classes()).toContain('font-mono');
      expect(badge.classes()).toContain('text-control');
      expect(badge.classes()).toContain('leading-none');
      expect(trigger.find('svg').exists()).toBe(true);

      wrapper.unmount();
    });

    it('flattens ReviewerIdentityCapsule, exposes honest connection status across open/bearer/reconnecting/offline modes, simplifies popover copy, and supports radiogroup arrow roving tabindex', async () => {
      // 1. Open mode disconnected
      const openWrap = mount(ReviewerIdentityCapsule, {
        props: {
          authMode: 'open',
          userName: '王校审',
          userRole: 'reviewer',
          userSub: 'local-session-abcdef123456',
          peerCount: 0,
          connectionState: 'disconnected',
        },
        attachTo: document.body,
      });

      const trigger = openWrap.get('[data-testid="btn-reviewer-identity"]');
      expect(trigger.classes()).toContain('min-h-8');
      expect(trigger.classes()).toContain('h-8');
      expect(trigger.classes()).not.toContain('min-h-[38px]');
      expect(trigger.classes()).not.toContain('shadow-capsule');
      expect(trigger.attributes('aria-label')).toContain('未连接');
      expect(trigger.attributes('title')).toBeUndefined();
      const openRoleBadge = trigger.get('[data-testid="reviewer-identity-role"]');
      expect(openRoleBadge.classes()).toContain('max-[640px]:hidden');
      expect(openRoleBadge.classes()).toContain('text-control');
      expect(openRoleBadge.classes()).toContain('leading-none');
      const openName = trigger.get('[data-testid="reviewer-identity-name"]');
      expect(openName.classes()).toContain('leading-[20px]');
      expect(openName.classes()).toContain('pr-px');

      // Open popover: simplified title, honest offline badge, muted short session id, radiogroup arrow roving
      await trigger.trigger('click');
      await flushPromises();

      const popover = openWrap.get('[data-testid="reviewer-identity-popover"]');
      expect(popover.text()).toContain('审图身份');
      expect(popover.text()).not.toContain('开放模式');
      expect(popover.get('[data-testid="reviewer-connection-badge"]').text()).toBe('未连接');

      const radios = popover.findAll('[role="radio"]');
      expect(radios).toHaveLength(4);
      expect(radios[0]!.attributes('aria-checked')).toBe('true');
      expect(radios[0]!.attributes('tabindex')).toBe('0');
      expect(radios[1]!.attributes('tabindex')).toBe('-1');

      await radios[0]!.trigger('keydown', { key: 'ArrowDown' });
      expect(radios[1]!.attributes('aria-checked')).toBe('true');
      expect(radios[1]!.attributes('tabindex')).toBe('0');
      expect(radios[0]!.attributes('tabindex')).toBe('-1');

      await radios[1]!.trigger('keydown', { key: 'ArrowUp' });
      expect(radios[0]!.attributes('aria-checked')).toBe('true');

      await radios[0]!.trigger('keydown', { key: 'ArrowLeft' });
      expect(radios[3]!.attributes('aria-checked')).toBe('true');

      await radios[3]!.trigger('keydown', { key: 'ArrowRight' });
      expect(radios[0]!.attributes('aria-checked')).toBe('true');

      // Reconnecting & connected popover badge honesty
      await openWrap.setProps({ connectionState: 'reconnecting' });
      expect(popover.get('[data-testid="reviewer-connection-badge"]').text()).toBe('重连中…');
      expect(trigger.attributes('aria-label')).toContain('重连中…');

      await openWrap.setProps({ connectionState: 'connected', peerCount: 2 });
      expect(popover.get('[data-testid="reviewer-connection-badge"]').text()).toBe('3 在线');
      expect(trigger.attributes('aria-label')).toContain('已连接');

      openWrap.unmount();

      // 2. Bearer mode: flat trigger (no shadow-capsule), status dot present, connection state in title & aria-label
      const bearerWrap = mount(ReviewerIdentityCapsule, {
        props: {
          authMode: 'bearer',
          userName: '张总工',
          userRole: 'admin',
          userSub: 'sso-user-99',
          peerCount: 1,
          connectionState: 'reconnecting',
        },
      });

      const locked = bearerWrap.get('[data-testid="reviewer-identity-locked"]');
      expect(locked.classes()).toContain('min-h-8');
      expect(locked.classes()).toContain('h-8');
      expect(locked.classes()).not.toContain('min-h-[38px]');
      expect(locked.classes()).not.toContain('shadow-capsule');
      expect(locked.find('[data-testid="reviewer-connection-dot"]').exists()).toBe(true);
      expect(locked.attributes('title')).toBeUndefined();
      expect(locked.attributes('aria-label')).toContain('重连中…');
      expect(locked.get('[data-testid="collab-peer-count"]').attributes('title')).toBeUndefined();
      expect(locked.get('[data-testid="reviewer-identity-role"]').classes()).toContain(
        'max-[640px]:hidden',
      );
      expect(locked.get('[data-testid="reviewer-identity-role"]').classes()).toContain(
        'text-control',
      );
      expect(locked.get('[data-testid="reviewer-identity-role"]').classes()).toContain(
        'leading-none',
      );

      bearerWrap.unmount();
    });
  });

  describe('Slice 4 — Downstream --xcad-topbar-offset Consumers', () => {
    it('wires dynamic --xcad-topbar-offset across DrawingLibraryView, sub-toolbars, and GridOverviewPanel', () => {
      const lib = mount(DrawingLibraryView, { props: { items: [] } });
      const libClasses = lib.get('[data-testid="drawing-library-view"]').classes();
      expect(libClasses).toContain('pt-[var(--xcad-topbar-offset,60px)]');
      expect(libClasses).not.toContain('pt-[64px]');
      lib.unmount();

      const compare = mount(CompareSubToolbar, {
        props: {
          mode: 'diff',
          visibility: { added: true, removed: true, unchanged: true },
          curtainEnabled: false,
          hotspotCount: 0,
          activeHotspotIndex: -1,
          overlaySheetCount: 0,
          tilesSyncing: false,
          registration: null,
        },
      });
      expect(compare.get('[data-testid="compare-sub-toolbar-wrapper"]').classes()).toContain(
        'top-[var(--xcad-topbar-offset,60px)]',
      );
      compare.unmount();

      const markupSub = mount(MarkupToolSubPanel, {
        props: {
          open: true,
          activeKind: 'text',
          activeColor: 'red',
          activeLineWidth: 2,
          stampPickerOpen: false,
          stampPreset: 'approved',
          stampCustomTitle: '',
          stampCustomAuthor: '',
          stampCustomDate: '',
          markupsVisible: true,
          canUndo: false,
          canRedo: false,
          itemCount: 0,
          ledgerOpen: false,
          reviewerRole: 'reviewer',
        },
      });
      expect(markupSub.get('[data-testid="markup-tool-subpanel"]').attributes('class')).toContain(
        'var(--xcad-topbar-offset,60px)',
      );
      markupSub.unmount();

      const markupLedger = mount(MarkupListPanel, {
        props: {
          open: true,
          items: [],
          selectedId: null,
          reviewerRole: 'reviewer',
          reviewerSub: 'user-zhang',
          client: new XCadClient({ baseUrl: 'http://localhost:8090' }),
          snapshotCache: new SnapshotBlobLruCache(4),
          activeDocId: 'doc-1',
          activeRevNo: 1,
        },
      });
      expect(markupLedger.get('[data-testid="markup-list-panel"]').classes()).toContain(
        'top-[var(--xcad-topbar-offset,60px)]',
      );
      markupLedger.unmount();

      const measure = mount(MeasureLedgerPanel, {
        props: {
          open: true,
          items: [],
          selectedId: null,
          displayUnit: 'mm',
          precision: 2,
          calibrationFactor: 1,
        },
      });
      expect(measure.get('[data-testid="measure-ledger-panel"]').classes()).toContain(
        'top-[var(--xcad-topbar-offset,60px)]',
      );
      measure.unmount();

      const grid = mount(GridOverviewPanel, { props: { open: true, items: [] } });
      expect(grid.get('[data-testid="grid-overview-panel"]').classes()).toContain(
        'top-[var(--xcad-topbar-offset,60px)]',
      );
      grid.unmount();
    });
  });

  describe('P1 Fixes — 1200px Right-Toolbar Collapse, Tablist Floor & Layout Tablist Async Race', () => {
    it('uses max-[1200px]:hidden on right-toolbar labels, preserves tablist min-width & focus-ring padding, guards active-drawing-title & tail overflow, and hides Bearer name on <=640px', () => {
      const longTitle = '示例园区一号楼北翼首层总图校审参考文件_复核版_A-102.dwg';
      const wrapper = mount(AppTopbar, {
        props: {
          ...baseIdentityProps,
          authMode: 'bearer',
          userName: '张总工超长姓名测试',
          activeView: 'workbench',
          activeDrawingTitle: longTitle,
          activeDrawingRevNo: 1,
          layouts: makeLayouts(['Model', '首层平面']),
          activeLayoutId: 'lay-0',
          visibleLayerCount: 4,
          totalLayerCount: 8,
        },
      });

      const rightBtnIds = [
        'btn-layer-manager',
        'btn-compare-drawings',
        'btn-export-print',
        'btn-display-settings',
      ];
      for (const id of rightBtnIds) {
        const btn = wrapper.get(`[data-testid="${id}"]`);
        const labelSpan = btn.findAll('span').find((s) => !s.attributes('data-testid'));
        expect(labelSpan?.exists()).toBe(true);
        expect(labelSpan!.classes()).toContain('max-[1200px]:hidden');
        expect(labelSpan!.classes()).not.toContain('max-[1024px]:hidden');
        expect(labelSpan!.classes()).not.toContain('max-[1025px]:hidden');
      }

      const switcher = wrapper.get('[data-testid="layout-switcher"]');
      expect(switcher.classes()).toContain('min-w-0');
      expect(switcher.classes()).toContain('shrink');
      expect(switcher.classes()).toContain('h-8');
      expect(switcher.classes()).not.toContain('p-0.5');
      const tablist = switcher.get('[role="tablist"]');
      expect(tablist.classes()).toContain('min-w-[84px]');
      expect(tablist.classes()).toContain('max-[480px]:min-w-0');
      expect(tablist.classes()).toContain('px-0.5');
      expect(tablist.classes()).not.toContain('p-0.5');
      const firstTab = tablist.get('[role="tab"]');
      expect(firstTab.classes()).toContain('h-[26px]');
      expect(firstTab.classes()).toContain('leading-none');

      const titleEl = wrapper.get('[data-testid="active-drawing-title"]');
      expect(titleEl.classes()).toContain('overflow-hidden');
      const spans = titleEl.findAll('span');
      expect(spans).toHaveLength(2);
      expect(spans[1]!.classes()).toContain('shrink-0');
      expect(spans[1]!.classes()).toContain('max-w-full');
      expect(spans[1]!.classes()).toContain('truncate');

      const bearerName = wrapper.get(
        '[data-testid="reviewer-identity-locked"] [data-testid="reviewer-identity-name"]',
      );
      expect(bearerName.classes()).toContain('max-[640px]:hidden');
      expect(bearerName.classes()).toContain('leading-[20px]');
      expect(bearerName.classes()).toContain('pr-px');

      wrapper.unmount();
    });

    it('cancels an in-flight slow layout fetch when arrowing back to the already-active layout in App.vue', async () => {
      let resolveSlowLayout!: (res: Response) => void;
      const slowLayoutPromise = new Promise<Response>((resolve) => {
        resolveSlowLayout = resolve;
      });

      const client = new XCadClient({
        baseUrl: 'http://127.0.0.1:8090',
        fetchImpl: async (input, init) => {
          const url = String(input);
          if (url.endsWith('/api/v1/health')) {
            return new Response(
              JSON.stringify({ status: 'ok', engine: 'xcad', xcfVersion: 1 }),
              { status: 200, headers: { 'Content-Type': 'application/json' } },
            );
          }
          if (url.endsWith('/api/v1/drawings') && init?.method === 'POST') {
            return new Response(
              JSON.stringify({
                docId: 'doc-race',
                title: 'race-layout.dxf',
                revId: 'rev-1',
                revNo: 1,
                sourceSha256: 'sha-race',
                sourceFormat: 'dxf',
                status: 'ready',
                createdAtMs: 1,
                layouts: [
                  {
                    layoutId: 'lay-a',
                    layoutIndex: 0,
                    name: 'Model',
                    isPaper: false,
                    primCount: 10,
                    xcfRawLen: 64,
                    xcfStoredLen: 64,
                    etag: 'ea',
                    encoderVersion: 2,
                    xcfUrl: '/api/v1/drawings/doc-race/layouts/lay-a/xcf',
                  },
                  {
                    layoutId: 'lay-b',
                    layoutIndex: 1,
                    name: 'SlowLayout',
                    isPaper: true,
                    primCount: 10,
                    xcfRawLen: 64,
                    xcfStoredLen: 64,
                    etag: 'eb',
                    encoderVersion: 2,
                    xcfUrl: '/api/v1/drawings/doc-race/layouts/lay-b/xcf',
                  },
                ],
              }),
              { status: 201, headers: { 'Content-Type': 'application/json' } },
            );
          }
          if (url.includes('/layouts/lay-a/xcf')) {
            return new Response(new Uint8Array(64), { status: 200 });
          }
          if (url.includes('/layouts/lay-b/xcf')) {
            return slowLayoutPromise;
          }
          return new Response('Not Found', { status: 404 });
        },
      });

      const wrapper = mount(App, { props: { client }, attachTo: document.body });
      const fileInput = wrapper.get('[data-testid="file-input"]').element as HTMLInputElement;
      const file = new File(['0\nEOF\n'], 'race-layout.dxf', { type: 'application/octet-stream' });
      Object.defineProperty(fileInput, 'files', { value: [file], configurable: true });
      await wrapper.get('[data-testid="file-input"]').trigger('change');

      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="layout-btn-Model"]').attributes('aria-selected')).toBe(
          'true',
        );
      });

      const modelTab = wrapper.get('[data-testid="layout-btn-Model"]');
      const slowTab = wrapper.get('[data-testid="layout-btn-SlowLayout"]');

      // ArrowRight starts slow fetch for SlowLayout (lay-b)
      await modelTab.trigger('keydown', { key: 'ArrowRight' });
      // Immediately ArrowLeft back to already-active Model (lay-a) before SlowLayout resolves
      await slowTab.trigger('keydown', { key: 'ArrowLeft' });

      // Now SlowLayout resolves late -> must be discarded so Model stays active
      resolveSlowLayout(new Response(new Uint8Array(64), { status: 200 }));
      await flushPromises();

      expect(wrapper.get('[data-testid="layout-btn-Model"]').attributes('aria-selected')).toBe(
        'true',
      );
      expect(wrapper.get('[data-testid="layout-btn-SlowLayout"]').attributes('aria-selected')).toBe(
        'false',
      );

      wrapper.unmount();
      client.dispose();
    });
  });
});
