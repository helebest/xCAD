import { mount } from '@vue/test-utils';
import { SNAP_MASK_ALL, SNAP_MASK_ENDPOINT, SNAP_MASK_MIDPOINT, XCadClient } from '@xcad/sdk';
import { describe, expect, it, vi } from 'vitest';
import App from './App.vue';
import AppBottomTelemetryBar from './components/AppBottomTelemetryBar.vue';
import AppLeftToolRail from './components/AppLeftToolRail.vue';
import AppTopbar from './components/AppTopbar.vue';
import XCadLogo from './components/XCadLogo.vue';
import { Button } from './components/ui/button';
import { handleStubDrawingFetch, openStubDrawingInApp } from './test-workbench-stub';

function createStubClient(): XCadClient {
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
      return new Response('Not Found', { status: 404 });
    },
  });
}

describe('PR 1 — xCAD Web v2.0.0 Brand & Dual-View Shell', () => {
  describe('XCadLogo.vue', () => {
    it('renders icon, wordmark, horizontal, and stacked variants using semantic CSS variables with zero hex colors', () => {
      const iconWrap = mount(XCadLogo, { props: { variant: 'icon', size: 48 } });
      expect(iconWrap.find('[data-testid="xcad-logo-icon"]').exists()).toBe(true);
      expect(iconWrap.find('[data-testid="xcad-logo-wordmark"]').exists()).toBe(false);
      expect(iconWrap.find('[data-testid="xcad-logo-construction-lines"]').exists()).toBe(true);
      expect(iconWrap.find('[data-testid="xcad-logo-snap-vertex"]').exists()).toBe(true);
      const iconHtml = iconWrap.html();
      expect(iconHtml).toContain('var(--color-foreground)');
      expect(iconHtml).toContain('var(--color-text-secondary)');
      expect(iconHtml).toContain('var(--color-focus-accent)');
      expect(iconHtml).not.toMatch(/#[0-9a-f]{3,8}\b/i);
      iconWrap.unmount();

      const wordmarkWrap = mount(XCadLogo, { props: { variant: 'wordmark', size: 24 } });
      expect(wordmarkWrap.find('[data-testid="xcad-logo-icon"]').exists()).toBe(false);
      expect(wordmarkWrap.find('[data-testid="xcad-logo-wordmark"]').exists()).toBe(true);
      expect(wordmarkWrap.html()).toContain('var(--color-focus-accent)');
      expect(wordmarkWrap.html()).toContain('var(--color-foreground)');
      expect(wordmarkWrap.html()).not.toMatch(/#[0-9a-f]{3,8}\b/i);
      wordmarkWrap.unmount();

      const horizontalWrap = mount(XCadLogo, { props: { variant: 'horizontal', size: 22 } });
      expect(horizontalWrap.find('[data-testid="xcad-logo-icon"]').exists()).toBe(true);
      expect(horizontalWrap.find('[data-testid="xcad-logo-wordmark"]').exists()).toBe(true);
      expect(horizontalWrap.attributes('data-variant')).toBe('horizontal');
      horizontalWrap.unmount();

      const stackedWrap = mount(XCadLogo, { props: { variant: 'stacked' } });
      expect(stackedWrap.find('[data-testid="xcad-logo-icon"]').exists()).toBe(true);
      expect(stackedWrap.find('[data-testid="xcad-logo-wordmark"]').exists()).toBe(true);
      expect(stackedWrap.find('[data-testid="xcad-logo-construction-lines"]').exists()).toBe(true);
      expect(stackedWrap.attributes('data-variant')).toBe('stacked');
      stackedWrap.unmount();
    });

    it('hides outer drafting construction lines at size <= 24 while keeping the amber center snap vertex', () => {
      const compact24 = mount(XCadLogo, { props: { variant: 'icon', size: 24 } });
      expect(compact24.find('[data-testid="xcad-logo-construction-lines"]').exists()).toBe(false);
      expect(compact24.find('[data-testid="xcad-logo-snap-vertex"]').exists()).toBe(true);
      expect(compact24.find('[data-testid="xcad-logo-snap-vertex"]').attributes('fill')).toBe(
        'var(--color-focus-accent)',
      );
      compact24.unmount();

      const compact20 = mount(XCadLogo, { props: { variant: 'icon', size: 20 } });
      expect(compact20.find('[data-testid="xcad-logo-construction-lines"]').exists()).toBe(false);
      expect(compact20.find('[data-testid="xcad-logo-snap-vertex"]').exists()).toBe(true);
      compact20.unmount();
    });
  });

  describe('Button.vue focus-accent activeTone', () => {
    it('applies data-active-tone="focus" and focus-accent semantic tokens on rail and ghost buttons', () => {
      const railBtn = mount(Button, {
        props: { variant: 'rail', size: 'rail', activeTone: 'focus', pressed: true },
        slots: { default: '平移' },
      });
      expect(railBtn.attributes('data-active-tone')).toBe('focus');
      const railClasses = railBtn.classes().join(' ');
      expect(railClasses).toContain('bg-focus-accent-surface');
      expect(railClasses).toContain('border-focus-accent-border');
      expect(railClasses).toContain('text-focus-accent');
      railBtn.unmount();

      const ghostBtn = mount(Button, {
        props: { variant: 'ghost', size: 'md', activeTone: 'focus', pressed: true },
        slots: { default: '捕捉' },
      });
      expect(ghostBtn.attributes('data-active-tone')).toBe('focus');
      const ghostClasses = ghostBtn.classes().join(' ');
      expect(ghostClasses).toContain('bg-focus-accent-surface');
      expect(ghostClasses).toContain('border-focus-accent-border');
      expect(ghostClasses).toContain('text-focus-accent');
      ghostBtn.unmount();
    });
  });

  describe('AppTopbar.vue', () => {
    const baseIdentityProps = {
      authMode: 'open',
      userName: '张工',
      roleLabel: null,
      peerCount: 0,
      connectionState: 'connected' as const,
    };

    const sampleLayouts = [
      {
        layoutId: 'lay-model',
        layoutIndex: 0,
        name: 'Model',
        isPaper: false,
        primCount: 120,
        xcfRawLen: 512,
        xcfStoredLen: 256,
        etag: 'e1',
        xcfUrl: '/api/v1/drawings/d1/layouts/lay-model/xcf',
      },
      {
        layoutId: 'lay-paper',
        layoutIndex: 1,
        name: '首层平面',
        isPaper: true,
        primCount: 40,
        xcfRawLen: 256,
        xcfStoredLen: 128,
        etag: 'e2',
        xcfUrl: '/api/v1/drawings/d1/layouts/lay-paper/xcf',
      },
    ];

    it('renders workbench mode with XCadLogo, 图纸库|审阅台 tabs, static filename [vN], and 4 two-char right actions (布局/图层/导出/设置)', async () => {
      const wrapper = mount(AppTopbar, {
        props: {
          ...baseIdentityProps,
          activeView: 'workbench',
          activeDrawingTitle: 'floorplan-main.dwg',
          activeDrawingRevNo: 3,
          layoutPanelOpen: false,
        },
      });

      expect(wrapper.find('[data-testid="xcad-logo"]').exists()).toBe(true);
      expect(wrapper.get('[data-testid="nav-tab-library"]').text()).toContain('图纸库');
      expect(wrapper.get('[data-testid="nav-tab-workbench"]').text()).toContain('审阅台');
      expect(wrapper.get('[data-testid="nav-tab-workbench"]').attributes('aria-pressed')).toBe('true');

      // Strictly single-drawing topbar (no horizontal tab strip or layout tablist)
      expect(wrapper.find('[data-testid="drawing-tab-strip"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="layout-switcher"]').exists()).toBe(false);
      expect(wrapper.get('[data-testid="active-drawing-title"]').text()).toBe(
        'floorplan-main.dwg',
      );
      const revBadge = wrapper.get('[data-testid="active-drawing-version"]');
      expect(revBadge.text().trim()).toBe('[v3]');
      expect(revBadge.classes()).toContain('tabular-nums');

      // Right-side workbench actions (4 equal-spaced 2-char buttons)
      expect(wrapper.get('[data-testid="btn-layout-switcher"]').text().trim()).toBe('布局');
      expect(wrapper.get('[data-testid="btn-layer-manager"]').text().trim()).toBe('图层');
      expect(wrapper.find('[data-testid="layer-count-badge"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="btn-compare-drawings"]').exists()).toBe(false);
      expect(wrapper.get('[data-testid="btn-export-print"]').text().trim()).toBe('导出');
      expect(wrapper.get('[data-testid="btn-display-settings"]').text().trim()).toBe('设置');
      expect(wrapper.find('[data-testid="reviewer-identity-capsule"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="btn-add-drawing"]').exists()).toBe(false);

      await wrapper.get('[data-testid="btn-layout-switcher"]').trigger('click');
      expect(wrapper.emitted('toggleLayouts')).toHaveLength(1);

      await wrapper.get('[data-testid="nav-tab-library"]').trigger('click');
      expect(wrapper.emitted('update:activeView')?.[0]).toEqual(['library']);

      await wrapper.get('[data-testid="btn-export-print"]').trigger('click');
      expect(wrapper.emitted('openPrint')).toHaveLength(1);

      wrapper.unmount();
    });

    it('renders library mode with 添加图纸 CTA and unified 设置 button while hiding workbench-only controls', async () => {
      const wrapper = mount(AppTopbar, {
        props: {
          ...baseIdentityProps,
          activeView: 'library',
          activeDrawingTitle: 'floorplan-main.dwg',
          activeDrawingRevNo: 3,
        },
      });

      expect(wrapper.get('[data-testid="nav-tab-library"]').attributes('aria-pressed')).toBe('true');
      expect(wrapper.get('[data-testid="btn-add-drawing"]').text()).toContain('添加图纸');
      expect(wrapper.find('[data-testid="reviewer-identity-capsule"]').exists()).toBe(true);

      // Library mode shows 添加图纸 + 设置 + ReviewerIdentityCapsule, while hiding workbench-only controls
      expect(wrapper.find('[data-testid="active-drawing-info"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="btn-layout-switcher"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="btn-layer-manager"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="btn-compare-drawings"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="btn-export-print"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="btn-display-settings"]').exists()).toBe(true);
      expect(wrapper.get('[data-testid="btn-display-settings"]').text().trim()).toBe('设置');

      await wrapper.get('[data-testid="btn-add-drawing"]').trigger('click');
      expect(wrapper.emitted('addDrawing')).toHaveLength(1);

      wrapper.unmount();
    });
  });

  describe('AppLeftToolRail.vue', () => {
    it('renders exact 9 items in Stitch v2.0.0 order with >= 24px targets and focus-accent active styling', async () => {
      const wrapper = mount(AppLeftToolRail, {
        props: {
          isFullscreen: false,
          activeTool: 'pan',
          measureActive: false,
          markupActive: false,
          searchPanelOpen: false,
          bookmarkPanelOpen: false,
        },
      });

      const buttons = wrapper.findAll('[data-testid="left-tool-rail"] button');
      expect(buttons).toHaveLength(8);

      const expectedLabels = ['全屏', '全图', '放大', '平移', '测量', '批注', '查找', '书签'];
      const expectedTestIds = [
        'tool-fullscreen',
        'tool-fit',
        'tool-zoom-window',
        'tool-pan',
        'tool-measure',
        'tool-markup',
        'tool-search',
        'tool-bookmarks',
      ];

      expect(buttons.map((b) => b.text().trim())).toEqual(expectedLabels);
      expect(buttons.map((b) => b.attributes('data-testid'))).toEqual(expectedTestIds);

      for (const btn of buttons) {
        const cls = btn.classes().join(' ');
        // Rail size uses 60x48px (>= 24px target size)
        expect(cls).toContain('min-h-[48px]');
        expect(cls).toContain('w-[60px]');
      }

      // Active tool ('平移') applies focus-accent semantic classes
      const panBtn = wrapper.get('[data-testid="tool-pan"]');
      expect(panBtn.attributes('aria-pressed')).toBe('true');
      expect(panBtn.attributes('data-active-tone')).toBe('focus');
      expect(panBtn.classes().join(' ')).toContain('bg-focus-accent-surface');
      expect(panBtn.classes().join(' ')).toContain('border-focus-accent-border');
      expect(panBtn.classes().join(' ')).toContain('text-focus-accent');

      await wrapper.get('[data-testid="tool-search"]').trigger('click');
      expect(wrapper.emitted('toggle-search')).toHaveLength(1);

      await wrapper.get('[data-testid="tool-pan"]').trigger('click');
      expect(wrapper.emitted('select-pan')).toHaveLength(1);

      // Single-focus rule: opening search or bookmarks removes highlight from 平移 & 放大
      await wrapper.setProps({ searchPanelOpen: true, bookmarkPanelOpen: false, activeTool: 'pan' });
      expect(wrapper.get('[data-testid="tool-search"]').attributes('aria-pressed')).toBe('true');
      expect(wrapper.get('[data-testid="tool-pan"]').attributes('aria-pressed')).toBe('false');
      expect(wrapper.get('[data-testid="tool-zoom-window"]').attributes('aria-pressed')).toBe('false');

      await wrapper.setProps({ searchPanelOpen: true, activeTool: 'zoom-window' });
      expect(wrapper.get('[data-testid="tool-zoom-window"]').attributes('aria-pressed')).toBe('false');

      await wrapper.setProps({ searchPanelOpen: false, bookmarkPanelOpen: true, activeTool: 'pan' });
      expect(wrapper.get('[data-testid="tool-bookmarks"]').attributes('aria-pressed')).toBe('true');
      expect(wrapper.get('[data-testid="tool-pan"]').attributes('aria-pressed')).toBe('false');
      expect(wrapper.get('[data-testid="tool-search"]').attributes('aria-pressed')).toBe('false');

      await wrapper.setProps({ searchPanelOpen: false, bookmarkPanelOpen: true, activeTool: 'zoom-window' });
      expect(wrapper.get('[data-testid="tool-zoom-window"]').attributes('aria-pressed')).toBe('false');

      // Closing both panels restores 平移 highlight
      await wrapper.setProps({ searchPanelOpen: false, bookmarkPanelOpen: false, activeTool: 'pan' });
      expect(wrapper.get('[data-testid="tool-pan"]').attributes('aria-pressed')).toBe('true');
      expect(wrapper.get('[data-testid="tool-bookmarks"]').attributes('aria-pressed')).toBe('false');

      wrapper.unmount();
    });

    it('treats tool-fullscreen as a transient viewport action: swaps outward/inward icon & aria-label, omits aria-pressed & amber highlight, and blurs on click', async () => {
      const wrapper = mount(AppLeftToolRail, {
        props: {
          isFullscreen: false,
          activeTool: 'pan',
        },
        attachTo: document.body,
      });

      const fsBtn = wrapper.get('[data-testid="tool-fullscreen"]');
      const panBtn = wrapper.get('[data-testid="tool-pan"]');
      const fsEl = fsBtn.element as HTMLButtonElement;

      // Default non-fullscreen: outward icon, aria-label="全屏", data-fullscreen="false", zero aria-pressed / amber highlight
      expect(fsBtn.text().trim()).toBe('全屏');
      expect(fsBtn.attributes('aria-label')).toBe('全屏');
      expect(fsBtn.attributes('aria-pressed')).toBeUndefined();
      expect(fsBtn.attributes('data-fullscreen')).toBe('false');
      expect(fsBtn.attributes('data-active-tone')).toBeUndefined();
      expect(fsBtn.classes().join(' ')).not.toContain('bg-focus-accent-surface');
      expect(fsBtn.classes().join(' ')).not.toContain('text-focus-accent');
      expect(fsBtn.get('svg path').attributes('d')).toContain('M8 3V5H4V9H2V3H8Z');

      // Clicking fullscreen (even keyboard-triggered click with detail=0) immediately blurs the button
      fsEl.focus();
      expect(document.activeElement).toBe(fsEl);
      await fsBtn.trigger('click', { detail: 0 });
      expect(wrapper.emitted('toggle-fullscreen')).toHaveLength(1);
      expect(document.activeElement).not.toBe(fsEl);

      // Entering fullscreen: inward RiFullscreenExitLine icon, aria-label="退出全屏", data-fullscreen="true", STILL zero aria-pressed / amber highlight, while 平移 stays amber active
      await wrapper.setProps({ isFullscreen: true });
      expect(fsBtn.text().trim()).toBe('全屏');
      expect(fsBtn.attributes('aria-label')).toBe('退出全屏');
      expect(fsBtn.attributes('aria-pressed')).toBeUndefined();
      expect(fsBtn.attributes('data-fullscreen')).toBe('true');
      expect(fsBtn.attributes('data-active-tone')).toBeUndefined();
      expect(fsBtn.classes().join(' ')).not.toContain('bg-focus-accent-surface');
      expect(fsBtn.classes().join(' ')).not.toContain('text-focus-accent');
      expect(fsBtn.get('svg path').attributes('d')).toContain('M18 7H22V9H16V3H18V7Z');
      expect(panBtn.attributes('aria-pressed')).toBe('true');
      expect(panBtn.classes().join(' ')).toContain('bg-focus-accent-surface');

      // Exiting fullscreen restores outward RiFullscreenLine icon and aria-label="全屏"
      await wrapper.setProps({ isFullscreen: false });
      expect(fsBtn.attributes('aria-label')).toBe('全屏');
      expect(fsBtn.attributes('data-fullscreen')).toBe('false');
      expect(fsBtn.get('svg path').attributes('d')).toContain('M8 3V5H4V9H2V3H8Z');

      wrapper.unmount();
    });
  });

  describe('AppBottomTelemetryBar.vue', () => {
    it('renders font-mono tabular-nums telemetry and OSnap F3 quick toggle + settings emit', async () => {
      const wrapper = mount(AppBottomTelemetryBar, {
        props: {
          coordText: 'X 1234.50 · Y 880.25',
          zoomPercent: 125.4,
          layoutName: 'Model',
          primitiveCount: 14820,
          tileMounted: 12,
          tileTotal: 36,
          isLoading: false,
          snapEnabled: true,
          snapMask: SNAP_MASK_ENDPOINT | SNAP_MASK_MIDPOINT,
          snapAperturePx: 12,
        },
        attachTo: document.body,
      });

      const coord = wrapper.get('[data-testid="coord-readout"]');
      expect(coord.text().trim()).toBe('X 1234.50 · Y 880.25');
      expect(coord.classes()).toContain('font-sans');
      expect(coord.classes()).toContain('text-control');
      expect(coord.classes()).toContain('tabular-nums');

      const zoom = wrapper.get('[data-testid="zoom-readout"]');
      expect(zoom.text().trim()).toBe('125%');
      expect(zoom.classes()).toContain('font-sans');
      expect(zoom.classes()).toContain('text-control');
      expect(zoom.classes()).toContain('tabular-nums');

      const prims = wrapper.get('[data-testid="prim-readout"]');
      expect(prims.text().trim()).toBe('14,820');
      expect(prims.classes()).toContain('font-sans');
      expect(prims.classes()).toContain('text-control');
      expect(prims.classes()).toContain('tabular-nums');

      const tiles = wrapper.get('[data-testid="tile-progress-readout"]');
      expect(tiles.text().trim()).toBe('12/36');
      expect(tiles.classes()).toContain('font-sans');
      expect(tiles.classes()).toContain('text-control');
      expect(tiles.classes()).toContain('tabular-nums');

      // Simplified OSnap toggle button (pure 捕捉 label, status & F3 preserved in aria-label) + settings open emit
      const toggleBtn = wrapper.get('[data-testid="btn-osnap-toggle"]');
      expect(toggleBtn.text().trim()).toBe('捕捉');
      expect(toggleBtn.attributes('aria-label')).toContain('F3');
      expect(toggleBtn.attributes('aria-label')).toContain('2');
      await toggleBtn.trigger('click');
      expect(wrapper.emitted('toggle-snap')).toEqual([[false]]);

      await wrapper.get('[data-testid="btn-osnap-settings"]').trigger('click');
      expect(wrapper.emitted('open-snap-settings')).toHaveLength(1);

      await wrapper.setProps({ snapEnabled: false, snapMask: SNAP_MASK_ALL });
      expect(toggleBtn.attributes('aria-label')).toContain('已关闭');

      wrapper.unmount();
    });
  });

  describe('App.vue dual-view integration', () => {
    it('defaults to 图纸库 on standalone / and switches cleanly to 审阅台 (8-item rail) and back', async () => {
      const client = createStubClient();
      const wrapper = mount(App, { props: { client } });

      // Default view on standalone / is 图纸库 (Drawing Library)
      expect(wrapper.find('[data-testid="app-topbar"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="drawing-tab-strip"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="btn-toggle-grid"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="drawing-library-view"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="btn-add-drawing"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="btn-display-settings"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="left-tool-rail"]').exists()).toBe(false);

      // Switch to 审阅台 -> empty workbench shields left rail until a drawing is loaded
      await wrapper.get('[data-testid="nav-tab-workbench"]').trigger('click');
      expect(wrapper.find('[data-testid="drawing-library-view"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="empty-prompt"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="left-tool-rail"]').exists()).toBe(false);

      // Load a drawing -> 8-item left rail appears cleanly
      await openStubDrawingInApp(wrapper);
      expect(wrapper.findAll('[data-testid="left-tool-rail"] button')).toHaveLength(8);

      // Switch back to 图纸库
      await wrapper.get('[data-testid="nav-tab-library"]').trigger('click');
      expect(wrapper.find('[data-testid="drawing-library-view"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="left-tool-rail"]').exists()).toBe(false);

      wrapper.unmount();
      client.dispose();
    });

    it('closes osnap-popover on second btn-osnap-settings click, hides floating panels in library view, and shields workbench shortcuts in library view', async () => {
      const client = createStubClient();
      const wrapper = mount(App, {
        props: { client, initialView: 'workbench' },
        attachTo: document.body,
      });
      await openStubDrawingInApp(wrapper);

      // 1. btn-osnap-settings toggles osnap-popover/snap-settings-panel open on 1st click and closed on 2nd click
      const snapBtn = wrapper.get('[data-testid="btn-osnap-settings"]');
      await snapBtn.trigger('click');
      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="snap-settings-panel"]').exists()).toBe(true);
      });
      expect(snapBtn.attributes('aria-expanded')).toBe('true');

      await snapBtn.trigger('click');
      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="snap-settings-panel"]').exists()).toBe(false);
      });
      expect(snapBtn.attributes('aria-expanded')).toBe('false');

      // 2. Open LayerPanel in workbench -> switch to 图纸库 -> LayerPanel must be hidden
      await wrapper.get('[data-testid="btn-layer-manager"]').trigger('click');
      expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(true);
      await wrapper.get('[data-testid="nav-tab-library"]').trigger('click');
      expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(false);

      // 3. Workbench shortcuts (Ctrl+P, Ctrl+F, F3) are shielded while in 图纸库 view
      const ctrlP = new KeyboardEvent('keydown', { key: 'p', ctrlKey: true, cancelable: true });
      window.dispatchEvent(ctrlP);
      expect(ctrlP.defaultPrevented).toBe(false);
      expect(wrapper.find('[data-testid="print-export-dialog"][open]').exists()).toBe(false);

      const f3Ev = new KeyboardEvent('keydown', { key: 'F3', cancelable: true });
      window.dispatchEvent(f3Ev);
      expect(f3Ev.defaultPrevented).toBe(false);

      const ctrlF = new KeyboardEvent('keydown', { key: 'f', ctrlKey: true, cancelable: true });
      window.dispatchEvent(ctrlF);
      expect(ctrlF.defaultPrevented).toBe(false);
      expect(wrapper.find('[data-testid="drawing-library-view"]').exists()).toBe(true);

      wrapper.unmount();
      client.dispose();
    });
  });
});
