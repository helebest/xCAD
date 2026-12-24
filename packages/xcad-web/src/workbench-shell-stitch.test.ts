import { flushPromises, mount } from '@vue/test-utils';
import {
  SNAP_MASK_ALL,
  SNAP_MASK_ENDPOINT,
  SNAP_MASK_MIDPOINT,
  XCadClient,
  type LayoutDto,
  type ViewerLayerState,
} from '@xcad/sdk';
import { describe, expect, it } from 'vitest';
import App, { resolveLegacyTopbarFeatures } from './App.vue';
import AppBottomTelemetryBar from './components/AppBottomTelemetryBar.vue';
import AppTopbar from './components/AppTopbar.vue';
import DisplaySettingsPanel from './components/DisplaySettingsPanel.vue';
import LayerPanel from './components/LayerPanel.vue';
import LayoutPanel from './components/LayoutPanel.vue';
import ReviewerIdentityCapsule from './components/ReviewerIdentityCapsule.vue';
import SnapControlCapsule from './components/SnapControlCapsule.vue';
import SnapSettingsPanel from './components/SnapSettingsPanel.vue';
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
      if (url.endsWith('/api/v1/drawings')) {
        return new Response(JSON.stringify([]), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      return new Response('Not Found', { status: 404 });
    },
  });
}

const baseIdentityProps = {
  authMode: 'open' as const,
  userName: '张工',
  roleLabel: null,
  peerCount: 0,
  connectionState: 'connected' as const,
};

function makeLayouts(names: string[]): LayoutDto[] {
  return names.map((name, idx) => ({
    layoutId: `lay-${idx}`,
    layoutIndex: idx,
    name,
    isPaper: idx > 0,
    primCount: 100 + idx * 25,
    xcfRawLen: 512,
    xcfStoredLen: 256,
    etag: `e-${idx}`,
    xcfUrl: `/api/v1/drawings/d1/layouts/lay-${idx}/xcf`,
  }));
}

describe('PR 1 — Stitch Workbench Shell Alignment', () => {
  describe('Slice 1: LayoutPanel.vue', () => {
    it('renders top-right FloatingPanel with title 布局列表, count badge, listbox semantics, and amber check on active layout', async () => {
      const layouts = makeLayouts(['Model', '首层平面', '核心筒详图']);
      const wrapper = mount(LayoutPanel, {
        props: {
          open: true,
          layouts,
          activeLayoutId: 'lay-1',
        },
        attachTo: document.body,
      });

      const panel = wrapper.get('[data-testid="layout-panel"]');
      expect(panel.element.tagName).toBe('ASIDE');
      expect(panel.classes()).toContain('right-3');
      expect(wrapper.get('#layout-panel-title').text()).toBe('布局列表');
      expect(wrapper.get('[data-testid="layout-total-count"]').text()).toBe('3');

      const listbox = wrapper.get('[role="listbox"][aria-label="模型与布局选择"]');
      const options = listbox.findAll('[role="option"]');
      expect(options).toHaveLength(3);

      // Active row: lay-1 ('首层平面')
      const activeOpt = wrapper.get('[data-testid="layout-option-首层平面"]');
      expect(activeOpt.attributes('aria-selected')).toBe('true');
      expect(activeOpt.attributes('tabindex')).toBe('0');
      expect(activeOpt.classes()).toContain('bg-surface-container');
      expect(activeOpt.classes()).toContain('border-outline');
      expect(activeOpt.classes()).toContain('text-foreground');
      expect(activeOpt.classes()).toContain('font-medium');
      expect(activeOpt.find('svg').exists()).toBe(true);
      expect(activeOpt.find('svg').classes()).toContain('text-focus-accent');

      // Inactive row: lay-0 ('Model')
      const inactiveOpt = wrapper.get('[data-testid="layout-option-Model"]');
      expect(inactiveOpt.attributes('aria-selected')).toBe('false');
      expect(inactiveOpt.attributes('tabindex')).toBe('-1');
      expect(inactiveOpt.classes()).toContain('bg-surface-dim');
      expect(inactiveOpt.classes()).toContain('border-border-subtle');
      expect(inactiveOpt.classes()).toContain('text-text-secondary');
      expect(inactiveOpt.find('svg').exists()).toBe(false);

      // Clicking an option emits selectLayout
      await wrapper.get('[data-testid="layout-option-核心筒详图"]').trigger('click');
      expect(wrapper.emitted('selectLayout')?.[0]).toEqual([layouts[2]]);

      // Close button emits close
      await wrapper.get('[data-testid="layouts-close"]').trigger('click');
      expect(wrapper.emitted('close')).toHaveLength(1);

      wrapper.unmount();
    });

    it('supports full ArrowDown, ArrowUp, Home, End, Enter, and Space keyboard roving navigation inside listbox', async () => {
      const layouts = makeLayouts(['Model', '首层平面', '核心筒详图']);
      const wrapper = mount(LayoutPanel, {
        props: {
          open: true,
          layouts,
          activeLayoutId: 'lay-0',
        },
        attachTo: document.body,
      });

      const opt0 = wrapper.get('[data-testid="layout-option-Model"]');
      const opt1 = wrapper.get('[data-testid="layout-option-首层平面"]');
      const opt2 = wrapper.get('[data-testid="layout-option-核心筒详图"]');

      (opt0.element as HTMLElement).focus();
      expect(document.activeElement).toBe(opt0.element);

      // ArrowDown moves focus to opt1
      await opt0.trigger('keydown', { key: 'ArrowDown' });
      expect(document.activeElement).toBe(opt1.element);

      // End jumps to last option
      await opt1.trigger('keydown', { key: 'End' });
      expect(document.activeElement).toBe(opt2.element);

      // ArrowDown wraps to first option
      await opt2.trigger('keydown', { key: 'ArrowDown' });
      expect(document.activeElement).toBe(opt0.element);

      // ArrowUp wraps to last option
      await opt0.trigger('keydown', { key: 'ArrowUp' });
      expect(document.activeElement).toBe(opt2.element);

      // Home jumps to first option
      await opt2.trigger('keydown', { key: 'Home' });
      expect(document.activeElement).toBe(opt0.element);

      // ArrowDown updates roving tabindex & moves focus, then Enter selects opt1
      expect(opt0.attributes('tabindex')).toBe('0');
      expect(opt1.attributes('tabindex')).toBe('-1');
      await opt0.trigger('keydown', { key: 'ArrowDown' });
      expect(document.activeElement).toBe(opt1.element);
      expect(opt0.attributes('tabindex')).toBe('-1');
      expect(opt1.attributes('tabindex')).toBe('0');
      await opt1.trigger('keydown', { key: 'Enter' });
      expect(wrapper.emitted('selectLayout')?.[0]).toEqual([layouts[1]]);

      // ArrowDown then Space selects opt2
      await opt1.trigger('keydown', { key: 'ArrowDown' });
      expect(document.activeElement).toBe(opt2.element);
      expect(opt2.attributes('tabindex')).toBe('0');
      await opt2.trigger('keydown', { key: ' ' });
      expect(wrapper.emitted('selectLayout')?.[1]).toEqual([layouts[2]]);

      // When activeLayoutId finishes changing asynchronously while DOM focus remains on opt2,
      // roving tabindex="0" stays on the focused option rather than jumping away
      await wrapper.setProps({ activeLayoutId: layouts[1]!.layoutId });
      expect(document.activeElement).toBe(opt2.element);
      expect(opt2.attributes('tabindex')).toBe('0');
      expect(opt1.attributes('tabindex')).toBe('-1');

      wrapper.unmount();
    });

    it('renders empty state when layouts array is empty and unmounts cleanly when open=false', async () => {
      const wrapper = mount(LayoutPanel, {
        props: {
          open: true,
          layouts: [],
          activeLayoutId: null,
        },
      });
      expect(wrapper.get('[data-testid="layout-total-count"]').text()).toBe('0');
      expect(wrapper.text()).toContain('尚未加载图纸布局');

      await wrapper.setProps({ open: false });
      expect(wrapper.find('[data-testid="layout-panel"]').exists()).toBe(false);
      wrapper.unmount();
    });
  });

  describe('Slice 2: AppTopbar.vue & ReviewerIdentityCapsule.vue', () => {
    it('renders pure static center "文件名 [vN]" with no horizontal layout tablist, and 4 equal-spaced 2-char right buttons (布局/图层/导出/设置) with no separators or layer count badge', async () => {
      const wrapper = mount(AppTopbar, {
        props: {
          ...baseIdentityProps,
          activeView: 'workbench',
          activeDrawingTitle: 'floorplan-level-1.dwg',
          activeDrawingRevNo: 3,
          layoutPanelOpen: true,
          layerPanelOpen: false,
          showWorkbenchTools: true,
        },
        attachTo: document.body,
      });

      // Center zone: pure static 文件名 [vN], no horizontal layout tablist
      expect(wrapper.find('[data-testid="layout-switcher"]').exists()).toBe(false);
      expect(wrapper.get('[data-testid="active-drawing-title"]').text()).toBe('floorplan-level-1.dwg');
      const ver = wrapper.get('[data-testid="active-drawing-version"]');
      expect(ver.text().trim()).toBe('[v3]');
      expect(ver.classes()).toContain('select-none');
      expect(ver.classes()).toContain('pointer-events-none');
      expect(ver.classes()).toContain('tabular-nums');
      expect(wrapper.get('[data-testid="active-drawing-info"]').classes()).toContain('gap-1.5');

      // Right zone: 4 equal-spaced 2-char buttons, no separator, no compare button by default, no layer-count-badge
      const rightToolbar = wrapper.get('[role="toolbar"][aria-label="审阅台顶栏工具"]');
      expect(rightToolbar.find('[role="separator"]').exists()).toBe(false);
      expect(rightToolbar.find('[data-testid="btn-compare-drawings"]').exists()).toBe(false);
      expect(rightToolbar.find('[data-testid="layer-count-badge"]').exists()).toBe(false);

      const layoutBtn = rightToolbar.get('[data-testid="btn-layout-switcher"]');
      expect(layoutBtn.text().trim()).toBe('布局');
      expect(layoutBtn.attributes('aria-pressed')).toBe('true');
      expect(layoutBtn.attributes('aria-expanded')).toBe('true');
      await layoutBtn.trigger('click');
      expect(wrapper.emitted('toggleLayouts')).toHaveLength(1);

      const layerBtn = rightToolbar.get('[data-testid="btn-layer-manager"]');
      expect(layerBtn.text().trim()).toBe('图层');
      expect(layerBtn.attributes('aria-label')).toBe('图层');

      const exportBtn = rightToolbar.get('[data-testid="btn-export-print"]');
      expect(exportBtn.text().trim()).toBe('导出');
      expect(exportBtn.attributes('aria-label')).toBe('导出');

      const settingsBtn = rightToolbar.get('[data-testid="btn-display-settings"]');
      expect(settingsBtn.text().trim()).toBe('设置');
      expect(settingsBtn.attributes('aria-label')).toBe('设置');

      // Switch to library view -> unified 2-char 设置 button with zero label jump
      await wrapper.setProps({ activeView: 'library' });
      expect(wrapper.get('[data-testid="btn-display-settings"]').text().trim()).toBe('设置');
      expect(wrapper.get('[data-testid="btn-display-settings"]').attributes('aria-label')).toBe('设置');
      expect(wrapper.find('[data-testid="btn-layout-switcher"]').exists()).toBe(false);

      // Opt-in diagnostic features mount legacy compare button & revision-badge slot only when explicitly enabled
      await wrapper.setProps({
        activeView: 'workbench',
        enableLegacyCompare: true,
        enableLegacyRevisionMenu: true,
      });
      expect(wrapper.find('[data-testid="btn-compare-drawings"]').exists()).toBe(true);

      wrapper.unmount();
    });

    it('converges ReviewerIdentityCapsule trigger to a 28x28 circular avatar with conditional connection dot in both open and bearer modes', async () => {
      const openWrap = mount(ReviewerIdentityCapsule, {
        props: {
          authMode: 'open',
          userName: '演示用户 1',
          avatarText: '1',
          roleLabel: null,
          peerCount: 2,
          connectionState: 'connected',
          inCollabRoom: true,
        },
        attachTo: document.body,
      });
      try {
        const trigger = openWrap.get('[data-testid="btn-reviewer-identity"]');
        expect(trigger.classes()).toContain('w-7');
        expect(trigger.classes()).toContain('h-7');
        expect(trigger.classes()).toContain('rounded-full');
        expect(trigger.get('[data-testid="reviewer-avatar-initial"]').text().trim()).toBe('1');
        const dot = trigger.get('[data-testid="reviewer-connection-dot"]');
        expect(dot.classes()).toContain('rounded-full');
        expect(dot.classes()).toContain('bg-status-success');
        expect(trigger.attributes('aria-label')).toContain('演示用户 1');
        expect(trigger.attributes('aria-label')).toContain('3 人在线');

        await trigger.trigger('click');
        await flushPromises();
        const popover = document.body.querySelector('[data-testid="reviewer-identity-popover"]');
        expect(popover?.textContent).toContain('审图身份');
        expect(
          popover?.querySelector('[data-testid="reviewer-connection-badge"]')?.textContent?.trim(),
        ).toBe('3 在线');
      } finally {
        openWrap.unmount();
      }

      // Bearer mode: also 28x28 circular avatar, clicking opens read-only locked identity card
      const bearerWrap = mount(ReviewerIdentityCapsule, {
        props: {
          authMode: 'bearer',
          userName: 'alice',
          roleLabel: '系统管理员',
          peerCount: 1,
          connectionState: 'reconnecting',
          inCollabRoom: true,
        },
        attachTo: document.body,
      });
      try {
        const lockedTrigger = bearerWrap.get('[data-testid="reviewer-identity-locked"]');
        expect(lockedTrigger.classes()).toContain('w-7');
        expect(lockedTrigger.classes()).toContain('h-7');
        expect(lockedTrigger.classes()).toContain('rounded-full');
        expect(lockedTrigger.get('[data-testid="reviewer-avatar-initial"]').text().trim()).toBe('A');
        expect(lockedTrigger.get('[data-testid="reviewer-connection-dot"]').classes()).toContain(
          'bg-status-warning',
        );

        await lockedTrigger.trigger('click');
        await flushPromises();
        const lockedPop = document.body.querySelector('[data-testid="reviewer-identity-popover"]');
        expect(lockedPop?.textContent).toContain('审图身份');
        expect(
          lockedPop?.querySelector('[data-testid="reviewer-identity-name"]')?.textContent?.trim(),
        ).toBe('alice');
        expect(
          lockedPop?.querySelector('[data-testid="reviewer-identity-role"]')?.textContent?.trim(),
        ).toContain('管理员');
        expect(
          lockedPop?.querySelector('[data-testid="reviewer-connection-badge"]')?.textContent?.trim(),
        ).toBe('重连中…');
        expect(lockedPop?.querySelector('input')).toBeNull();
      } finally {
        bearerWrap.unmount();
      }
    });
  });

  describe('Slice 3: LayerPanel.vue & DisplaySettingsPanel.vue (3-Theme)', () => {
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
        visible: false,
        frozen: false,
        locked: false,
        plottable: true,
        isAci7: false,
        defaultLwt01mm: 25,
        aciIndex: 1,
        runtimeVisible: false,
        primCount: 12,
      },
    ];

    it('renames LayerPanel to 图层列表, removes Xref tab/placeholder, and adds filter clear button', async () => {
      const wrapper = mount(LayerPanel, {
        props: { open: true, layers: sampleLayers, theme: 'dark' },
      });

      expect(wrapper.get('#layer-panel-title').text()).toBe('图层列表');
      expect(wrapper.get('[data-testid="layers-close"]').attributes('aria-label')).toBe('关闭图层列表');
      expect(wrapper.get('[data-testid="layer-visible-ratio"]').text()).toBe('1/2');
      expect(wrapper.find('[data-testid="layer-tab-layers"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="layer-tab-xrefs"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="layer-xref-empty"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="layer-filter-clear"]').exists()).toBe(false);

      // Sticky filter input stays outside ScrollArea and clears cleanly via button
      const scroller = wrapper.get('.xcad-scroller').element;
      const input = wrapper.get('[data-testid="layer-filter-input"]');
      expect(scroller.contains(input.element)).toBe(false);

      await input.setValue('WALL');
      expect(wrapper.find('[data-testid="layer-row-A-WALL"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="layer-row-A-DOOR"]').exists()).toBe(false);
      const clearBtn = wrapper.get('[data-testid="layer-filter-clear"]');
      await clearBtn.trigger('click');
      expect((input.element as HTMLInputElement).value).toBe('');
      expect(wrapper.find('[data-testid="layer-row-A-DOOR"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="layer-filter-clear"]').exists()).toBe(false);

      wrapper.unmount();
    });

    it('renames DisplaySettingsPanel to 设置 and removes system theme option across theme-only and full modes while retaining all engineering controls', async () => {
      const baseProps = {
        open: true,
        themePreference: 'dark' as const,
        resolvedTheme: 'dark' as const,
        showLineweight: true,
        showText: true,
        showMinimap: true,
        showUcsIcon: true,
        viewRotationDeg: 0,
        watermarkEnabled: false,
        watermarkEnforced: false,
      };

      const fullWrap = mount(DisplaySettingsPanel, {
        props: { ...baseProps, mode: 'full' },
      });
      expect(fullWrap.get('#display-settings-title').text()).toBe('设置');
      expect(fullWrap.get('[data-testid="display-settings-close"]').attributes('aria-label')).toBe('关闭设置');
      expect(fullWrap.find('[data-testid="theme-option-dark"]').exists()).toBe(true);
      expect(fullWrap.find('[data-testid="theme-option-light"]').exists()).toBe(true);
      expect(fullWrap.find('[data-testid="theme-option-gray"]').exists()).toBe(true);
      expect(fullWrap.find('[data-testid="theme-option-system"]').exists()).toBe(false);
      // Engineering controls remain intact
      expect(fullWrap.find('[data-testid="toggle-lineweight"]').exists()).toBe(true);
      expect(fullWrap.find('[data-testid="toggle-show-text"]').exists()).toBe(true);
      expect(fullWrap.find('[data-testid="toggle-show-minimap"]').exists()).toBe(true);
      expect(fullWrap.find('[data-testid="toggle-show-ucs-icon"]').exists()).toBe(true);
      expect(fullWrap.find('[data-testid="view-rotation-90"]').exists()).toBe(true);
      expect(fullWrap.find('[data-testid="toggle-watermark"]').exists()).toBe(true);
      expect(fullWrap.find('[data-testid="diagnostics-disclosure"]').exists()).toBe(false);
      fullWrap.unmount();

      const themeOnlyWrap = mount(DisplaySettingsPanel, {
        props: { ...baseProps, mode: 'theme-only' },
      });
      expect(themeOnlyWrap.get('#display-settings-title').text()).toBe('设置');
      expect(themeOnlyWrap.find('[data-testid="theme-option-dark"]').exists()).toBe(true);
      expect(themeOnlyWrap.find('[data-testid="theme-option-light"]').exists()).toBe(true);
      expect(themeOnlyWrap.find('[data-testid="theme-option-gray"]').exists()).toBe(true);
      expect(themeOnlyWrap.find('[data-testid="theme-option-system"]').exists()).toBe(false);
      expect(themeOnlyWrap.find('[data-testid="toggle-lineweight"]').exists()).toBe(false);
      themeOnlyWrap.unmount();
    });
  });

  describe('Slice 4: AppBottomTelemetryBar.vue, SnapControlCapsule.vue & SnapSettingsPanel.vue', () => {
    it('places fixed-width truncated 布局 slot leftmost before 坐标, uses fixed right-aligned numeric slots, and simplifies SnapControlCapsule to pure 捕捉', async () => {
      const wrapper = mount(AppBottomTelemetryBar, {
        props: {
          coordText: 'X 1234.23 · Y 8230.11',
          coordXText: '1234.23',
          coordYText: '8230.11',
          zoomPercent: 125,
          layoutName: '建筑首层平面施工图_A-102_复核布局',
          primitiveCount: 14820,
          tileMounted: 36,
          tileTotal: 36,
          snapEnabled: true,
          snapMask: SNAP_MASK_ENDPOINT | SNAP_MASK_MIDPOINT,
          snapAperturePx: 12,
        },
        attachTo: document.body,
      });

      const footer = wrapper.get('[data-testid="status-capsule"]');
      const html = footer.html();
      const layoutIdx = html.indexOf('data-testid="layout-readout"');
      const coordIdx = html.indexOf('data-testid="coord-readout"');
      const zoomIdx = html.indexOf('data-testid="zoom-readout"');
      const primIdx = html.indexOf('data-testid="prim-readout"');
      const tileIdx = html.indexOf('data-testid="tile-progress-readout"');
      expect(layoutIdx).toBeGreaterThan(-1);
      expect(layoutIdx).toBeLessThan(coordIdx);
      expect(coordIdx).toBeLessThan(zoomIdx);
      expect(zoomIdx).toBeLessThan(primIdx);
      expect(primIdx).toBeLessThan(tileIdx);

      // Fixed-width truncated layout slot preserves flex middle-ellipsis (not block!) and collapses < 640px
      const layoutSlot = wrapper.get('[data-testid="layout-slot"]');
      expect(layoutSlot.text()).toContain('布局');
      expect(layoutSlot.classes()).toContain('max-[640px]:hidden');
      const layoutReadout = wrapper.get('[data-testid="layout-readout"]');
      expect(layoutReadout.text()).toBe('建筑首层平面施工图_A-102_复核布局');
      expect(layoutReadout.classes()).toContain('font-sans');
      expect(layoutReadout.classes()).toContain('text-control');
      expect(layoutReadout.classes()).toContain('flex');
      expect(layoutReadout.classes()).not.toContain('block');
      const layoutParts = layoutReadout.findAll('span');
      expect(layoutParts).toHaveLength(2);
      expect(layoutParts[1]?.text()).toBe('复核布局');
      expect(layoutSlot.html()).toContain('w-[76px]');
      expect(layoutSlot.html()).toContain('xl:w-[92px]');

      // Explicit Chinese labels + harmonious 12px font-sans tabular-nums numeric slots without extra Measure/OSnap clutter
      expect(footer.text()).toContain('坐标');
      expect(footer.text()).toContain('缩放比例');
      expect(footer.text()).toContain('图元数量');
      expect(footer.text()).toContain('瓦片数量');
      expect(wrapper.find('[data-testid="measure-space-badge"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="snap-kind-slot"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="snap-kind-mobile-slot"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="coord-unit-readout"]').exists()).toBe(false);

      const coordX = wrapper.get('[data-testid="coord-x-readout"]');
      const coordY = wrapper.get('[data-testid="coord-y-readout"]');
      expect(coordX.text().trim()).toBe('1234.23');
      expect(coordX.classes()).toContain('w-[12.5ch]');
      expect(coordX.classes()).toContain('font-sans');
      expect(coordX.classes()).toContain('text-control');
      expect(coordX.classes()).toContain('tabular-nums');
      expect(coordX.classes()).toContain('text-right');
      expect(coordX.classes()).toContain('overflow-hidden');
      expect(coordX.classes()).toContain('text-ellipsis');
      expect(coordX.attributes('title')).toBeUndefined();
      expect(coordY.text().trim()).toBe('8230.11');
      expect(coordY.classes()).toContain('w-[12.5ch]');
      expect(coordY.classes()).toContain('font-sans');
      expect(coordY.classes()).toContain('text-control');
      expect(coordY.classes()).toContain('tabular-nums');
      expect(coordY.classes()).toContain('text-right');
      expect(coordY.classes()).toContain('overflow-hidden');
      expect(coordY.classes()).toContain('text-ellipsis');
      expect(coordY.attributes('title')).toBeUndefined();
      await wrapper.get('[data-testid="coord-readout"]').trigger('mouseenter');
      expect(coordX.attributes('title')).toBe('1234.23');
      expect(coordY.attributes('title')).toBe('8230.11');
      await wrapper.get('[data-testid="coord-readout"]').trigger('mouseleave');

      const zoom = wrapper.get('[data-testid="zoom-readout"]');
      expect(zoom.text().trim()).toBe('125%');
      expect(zoom.classes()).toContain('w-[8.5ch]');
      expect(zoom.classes()).toContain('font-sans');
      expect(zoom.classes()).toContain('text-control');
      expect(zoom.classes()).toContain('tabular-nums');
      expect(zoom.classes()).toContain('text-right');
      expect(zoom.classes()).toContain('overflow-hidden');
      expect(zoom.classes()).toContain('text-ellipsis');
      expect(zoom.attributes('title')).toBe('125%');
      expect(zoom.element.parentElement?.className).toContain('max-[480px]:hidden');

      const prim = wrapper.get('[data-testid="prim-readout"]');
      expect(prim.text().trim()).toBe('14,820');
      expect(prim.classes()).toContain('w-[9.5ch]');
      expect(prim.classes()).toContain('font-sans');
      expect(prim.classes()).toContain('text-control');
      expect(prim.classes()).toContain('tabular-nums');
      expect(prim.classes()).toContain('text-right');
      expect(prim.classes()).toContain('overflow-hidden');
      expect(prim.classes()).toContain('text-ellipsis');
      expect(prim.attributes('title')).toBe('14,820');

      const tiles = wrapper.get('[data-testid="tile-progress-readout"]');
      expect(tiles.text().trim()).toBe('36/36');
      expect(tiles.classes()).toContain('w-[7ch]');
      expect(tiles.classes()).toContain('font-sans');
      expect(tiles.classes()).toContain('text-control');
      expect(tiles.classes()).toContain('tabular-nums');
      expect(tiles.classes()).toContain('text-right');
      expect(tiles.classes()).toContain('overflow-hidden');
      expect(tiles.classes()).toContain('text-ellipsis');
      expect(tiles.attributes('title')).toBe('36/36');
      expect(tiles.element.parentElement?.className).toContain('max-[1380px]:hidden');

      // Tile visibility breakpoint stays identical during streaming & measure/snap props (0 px width jitter)
      await wrapper.setProps({
        tileMounted: 4,
        tileTotal: 36,
        spaceBadge: '模型空间',
        coordUnit: 'mm',
        activeSnapLabel: '交点',
        activeSnapKind: 'intersection',
      });
      expect(
        wrapper.get('[data-testid="tile-progress-readout"]').element.parentElement?.className,
      ).toContain('max-[1380px]:hidden');
      expect(wrapper.find('[data-testid="measure-space-badge"]').exists()).toBe(false);
      await wrapper.get('[data-testid="coord-readout"]').trigger('mouseenter');
      expect(wrapper.get('[data-testid="coord-x-readout"]').attributes('title')).toBe('1234.23 mm');
      expect(wrapper.get('[data-testid="coord-y-readout"]').attributes('title')).toBe('8230.11 mm');
      await wrapper.get('[data-testid="coord-readout"]').trigger('mouseleave');
      expect(wrapper.get('[data-testid="coord-readout"]').attributes('aria-label')).toBe(
        '坐标（单位：mm）',
      );
      expect(wrapper.find('[data-testid="snap-kind-badge"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="coord-unit-readout"]').exists()).toBe(false);

      // Extreme survey coordinates (>12 chars bind title unhovered; <=12 chars bind lazily on hover), zoom >= 10000%, prim >= 1,000,000 keep full title while clipped
      await wrapper.setProps({
        coordXText: '-1234567.89',
        coordYText: '123456.123456',
        coordUnit: null,
        zoomPercent: 12500,
        primitiveCount: 1234567,
        tileMounted: 123,
        tileTotal: 456,
      });
      expect(wrapper.get('[data-testid="coord-x-readout"]').attributes('title')).toBeUndefined();
      expect(wrapper.get('[data-testid="coord-y-readout"]').attributes('title')).toBe(
        '123456.123456',
      );
      await wrapper.get('[data-testid="coord-readout"]').trigger('mouseenter');
      expect(wrapper.get('[data-testid="coord-x-readout"]').attributes('title')).toBe(
        '-1234567.89',
      );
      expect(wrapper.get('[data-testid="coord-y-readout"]').attributes('title')).toBe(
        '123456.123456',
      );
      await wrapper.get('[data-testid="coord-readout"]').trigger('mouseleave');
      expect(wrapper.get('[data-testid="zoom-readout"]').text().trim()).toBe('1.25e4%');
      expect(wrapper.get('[data-testid="zoom-readout"]').attributes('title')).toBe('12500%');
      expect(wrapper.get('[data-testid="prim-readout"]').attributes('title')).toBe('1,234,567');
      expect(wrapper.get('[data-testid="tile-progress-readout"]').attributes('title')).toBe(
        '123/456',
      );

      await wrapper.setProps({ zoomPercent: 9999 });
      expect(wrapper.get('[data-testid="zoom-readout"]').text().trim()).toBe('9999%');
      await wrapper.setProps({ zoomPercent: 71254 });
      expect(wrapper.get('[data-testid="zoom-readout"]').text().trim()).toBe('7.13e4%');
      expect(wrapper.get('[data-testid="zoom-readout"]').attributes('title')).toBe('71254%');
      await wrapper.setProps({ zoomPercent: 99996 });
      expect(wrapper.get('[data-testid="zoom-readout"]').text().trim()).toBe('1.00e5%');
      expect(wrapper.get('[data-testid="zoom-readout"]').attributes('title')).toBe('99996%');

      // Simplified SnapControlCapsule: pure icon + dot + 捕捉, no status text or F3 text
      const osnapToggle = wrapper.get('[data-testid="btn-osnap-toggle"]');
      expect(osnapToggle.text().trim()).toBe('捕捉');
      expect(osnapToggle.find('[data-testid="osnap-status-text"]').exists()).toBe(false);
      expect(osnapToggle.find('[data-testid="osnap-status-compact"]').exists()).toBe(false);
      expect(osnapToggle.text()).not.toContain('F3');
      expect(osnapToggle.attributes('aria-label')).toContain('F3');
      expect(wrapper.find('[data-testid="btn-osnap-settings"]').exists()).toBe(true);

      wrapper.unmount();
    });

    it('removes upcoming/待实现 disclosure completely from SnapSettingsPanel while preserving all 7 real snap modes', () => {
      const capsuleWrap = mount(SnapControlCapsule, {
        props: {
          enabled: true,
          mask: SNAP_MASK_ALL,
          aperturePx: 12,
        },
      });
      expect(capsuleWrap.get('[data-testid="btn-osnap-toggle"]').text().trim()).toBe('捕捉');
      capsuleWrap.unmount();

      const panelWrap = mount(SnapSettingsPanel, {
        props: {
          open: true,
          enabled: true,
          mask: SNAP_MASK_ALL,
          aperturePx: 12,
        },
      });
      expect(panelWrap.find('[data-testid="osnap-upcoming-disclosure"]').exists()).toBe(false);
      expect(panelWrap.find('[data-testid="osnap-mode-tangent-disabled"]').exists()).toBe(false);
      expect(panelWrap.find('[data-testid="snap-polar-tracking-disabled"]').exists()).toBe(false);
      expect(panelWrap.find('[data-testid="osnap-active-count"]').exists()).toBe(false);
      expect(panelWrap.text()).not.toContain('待实现');
      expect(panelWrap.findAll('input[data-testid^="osnap-mode-"]')).toHaveLength(7);
      panelWrap.unmount();
    });
  });

  describe('Slice 5: App.vue Single-Slot LayoutPanel, 3-Theme Fallback & Opt-In Diagnostic Features', () => {
    it('keeps legacy compare & revision features strictly off on default routes and enables only with explicit ?features= query', () => {
      expect(resolveLegacyTopbarFeatures('')).toEqual({ compare: false, revisions: false });
      expect(resolveLegacyTopbarFeatures('?view=workbench')).toEqual({
        compare: false,
        revisions: false,
      });
      expect(resolveLegacyTopbarFeatures('?docId=doc-123')).toEqual({
        compare: false,
        revisions: false,
      });
      expect(resolveLegacyTopbarFeatures('?features=compare')).toEqual({
        compare: true,
        revisions: false,
      });
      expect(resolveLegacyTopbarFeatures('?features=compare,revisions')).toEqual({
        compare: true,
        revisions: true,
      });
    });

    it('wires LayoutPanel into App.vue single-slot mutual exclusion, Escape close, ledger restoration, and falls back legacy system theme to dark', async () => {
      localStorage.setItem('xcad-color-scheme', 'system');
      const client = createStubClient();
      const wrapper = mount(App, {
        props: { client, initialView: 'workbench' },
        attachTo: document.body,
      });

      // Legacy 'system' in localStorage falls back to 'dark'
      expect(document.documentElement.getAttribute('data-theme')).toBe('dark');

      await openStubDrawingInApp(wrapper);

      // Default workbench route hides legacy compare & revision popover trigger
      expect(wrapper.find('[data-testid="btn-compare-drawings"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="btn-revision-history"]').exists()).toBe(false);
      expect(wrapper.get('[data-testid="active-drawing-version"]').text().trim()).toBe('[v1]');

      // Click topbar 布局 -> opens LayoutPanel in top-right slot
      await wrapper.get('[data-testid="btn-layout-switcher"]').trigger('click');
      expect(wrapper.find('[data-testid="layout-panel"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="layout-option-Model"]').exists()).toBe(true);

      // Mutual exclusion with LayerPanel
      await wrapper.get('[data-testid="btn-layer-manager"]').trigger('click');
      expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="layout-panel"]').exists()).toBe(false);

      // Reopen LayoutPanel and close with Escape
      await wrapper.get('[data-testid="btn-layout-switcher"]').trigger('click');
      expect(wrapper.find('[data-testid="layout-panel"]').exists()).toBe(true);
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
      await wrapper.vm.$nextTick();
      expect(wrapper.find('[data-testid="layout-panel"]').exists()).toBe(false);

      // Ledger restoration: open Measure mode + ledger, open LayoutPanel, close LayoutPanel -> MeasureLedgerPanel restores
      await wrapper.get('[data-testid="tool-measure"]').trigger('click');
      await wrapper.get('[data-testid="toggle-measure-ledger"]').trigger('click');
      expect(wrapper.find('[data-testid="measure-ledger-panel"]').exists()).toBe(true);

      await wrapper.get('[data-testid="btn-layout-switcher"]').trigger('click');
      expect(wrapper.find('[data-testid="layout-panel"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="measure-ledger-panel"]').exists()).toBe(false);

      await wrapper.get('[data-testid="layouts-close"]').trigger('click');
      expect(wrapper.find('[data-testid="layout-panel"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="measure-ledger-panel"]').exists()).toBe(true);

      wrapper.unmount();
      client.dispose();
      localStorage.clear();
    });
  });
});
