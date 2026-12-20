import fs from 'node:fs';
import path from 'node:path';
import {
  SNAP_MASK_ALL,
  SNAP_MASK_CENTER,
  SNAP_MASK_ENDPOINT,
  SNAP_MASK_INTERSECTION,
  SNAP_MASK_MIDPOINT,
  SNAP_MASK_NEAREST,
  SNAP_MASK_PERPENDICULAR,
  SNAP_MASK_QUADRANT,
  XCadClient,
} from '@xcad/sdk';
import { mount } from '@vue/test-utils';
import { nextTick } from 'vue';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import App from './App.vue';
import { handleStubDrawingFetch, openStubDrawingInApp } from './test-workbench-stub';
import AppBottomTelemetryBar from './components/AppBottomTelemetryBar.vue';
import AppLeftToolRail from './components/AppLeftToolRail.vue';
import SnapControlCapsule from './components/SnapControlCapsule.vue';
import SnapSettingsPanel from './components/SnapSettingsPanel.vue';
import { Switch } from './components/ui/switch';
import * as SnapOverlay from './snap-overlay';

function createStubClient(): XCadClient {
  return new XCadClient({
    baseUrl: 'http://127.0.0.1:8090',
    fetchImpl: async (input, init) => {
      const stub = handleStubDrawingFetch(input, init);
      if (stub) return stub;
      const url = String(input);
      if (url.endsWith('/api/v1/health')) {
        return new Response(JSON.stringify({ status: 'ok', engine: 'xcad', xcfVersion: 1 }), {
          status: 200,
          headers: { 'content-type': 'application/json' },
        });
      }
      if (url.endsWith('/api/v1/session')) {
        return new Response(
          JSON.stringify({
            authMode: 'open',
            userSub: 'local-reviewer',
            userName: '审图员',
            userRole: 'reviewer',
            watermarkEnforced: false,
            watermarkConfig: null,
          }),
          { status: 200, headers: { 'content-type': 'application/json' } },
        );
      }
      if (url.includes('/api/v1/drawings')) {
        return new Response(JSON.stringify([]), {
          status: 200,
          headers: { 'content-type': 'application/json' },
        });
      }
      return new Response('not found', { status: 404 });
    },
  });
}

describe('OSnap Impeccable Optimization — PR 1 (F1, F2, F3, F13, F15, F18, F19)', () => {
  beforeEach(() => {
    localStorage.clear();
  });

  it('F13: exports canonical SNAP_MODE_DESCRIPTORS from snap-overlay.ts in unified order', () => {
    const descriptors = (SnapOverlay as Record<string, unknown>).SNAP_MODE_DESCRIPTORS as
      | ReadonlyArray<{ id: string; bit: number; label: string; symbol: string }>
      | undefined;
    expect(descriptors).toBeDefined();
    expect(descriptors?.map((d) => d.id)).toEqual([
      'endpoint',
      'midpoint',
      'intersection',
      'perpendicular',
      'center',
      'quadrant',
      'nearest',
    ]);
    const combinedMask = descriptors?.reduce((acc, d) => acc | d.bit, 0);
    expect(combinedMask).toBe(SNAP_MASK_ALL);
  });

  it('F3: AppLeftToolRail renders strictly 8 items without tool-snap', () => {
    const wrapper = mount(AppLeftToolRail, {
      props: {
        activeTool: 'pan',
        measureActive: false,
        markupActive: false,
      },
    });
    const buttons = wrapper.findAll('button');
    expect(buttons).toHaveLength(8);
    expect(buttons.map((b) => b.attributes('data-testid'))).toEqual([
      'tool-fullscreen',
      'tool-fit',
      'tool-zoom-window',
      'tool-pan',
      'tool-measure',
      'tool-markup',
      'tool-search',
      'tool-bookmarks',
    ]);
    expect(wrapper.find('[data-testid="tool-snap"]').exists()).toBe(false);
    wrapper.unmount();
  });

  it('F2, F13, F19: SnapControlCapsule hosts SnapSettingsPanel in an upward Popover with disclosure ARIA and keyboard focus management', async () => {
    const wrapper = mount(SnapControlCapsule, {
      props: {
        enabled: true,
        mask: SNAP_MASK_ALL,
        aperturePx: 12,
        showTooltip: true,
        hasActiveDrawing: true,
      },
      attachTo: document.body,
    });

    const settingsBtn = wrapper.get('[data-testid="btn-osnap-settings"]');
    expect(settingsBtn.attributes('aria-pressed')).toBeUndefined();
    expect(settingsBtn.attributes('aria-expanded')).toBe('false');
    expect(settingsBtn.attributes('aria-controls')).toBe('osnap-popover');
    expect(settingsBtn.attributes('aria-haspopup')).toBe('dialog');

    await settingsBtn.trigger('click');
    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="osnap-popover"]').exists()).toBe(true);
    });
    expect(settingsBtn.attributes('aria-expanded')).toBe('true');

    // Renders single shared SnapSettingsPanel outside the bordered snap-control-capsule pill (no nested-cards / broken backdrop-blur)
    const capsulePill = wrapper.get('[data-testid="snap-control-capsule"]');
    const popover = wrapper.get('[data-testid="osnap-popover"]');
    expect(capsulePill.element.contains(popover.element)).toBe(false);
    expect(popover.attributes('id')).toBe('osnap-popover');
    const popoverContent = wrapper.get('[data-popover-content="true"]');
    expect(popoverContent.attributes('aria-labelledby')).toBe('snap-settings-title');
    expect(popoverContent.classes()).toContain('rounded-md');

    const embeddedPanel = popover.get('[data-testid="snap-settings-panel"]');
    expect(embeddedPanel.classes().join(' ')).toContain(
      'max-h-[min(640px,calc(100dvh-var(--xcad-topbar-offset,60px)-64px))]',
    );
    expect(popover.find('[data-testid="snap-tooltip-switch"]').exists()).toBe(true);
    expect(popover.find('[data-testid="osnap-mode-tangent-disabled"]').exists()).toBe(true);
    expect(popover.find('[data-testid="snap-polar-tracking-disabled"]').exists()).toBe(true);

    // Switch ARIA & Slider aria-valuetext
    const endpointSwitch = popover.get('[data-testid="osnap-mode-endpoint"]');
    expect(endpointSwitch.attributes('aria-checked')).toBe('true');
    expect(endpointSwitch.attributes('aria-label')).toBeUndefined();
    expect(popover.get('[data-testid="osnap-aperture-slider"]').attributes('aria-valuetext')).toBe(
      '12 px',
    );

    // Focus deterministically lands on snap-master-switch (NOT btn-osnap-select-all)
    await nextTick();
    expect(document.activeElement).toBe(popover.get('[data-testid="snap-master-switch"]').element);

    // Modal <dialog open> shields Escape so background popover does not steal Escape from modal dialogs
    const modal = document.createElement('dialog');
    modal.setAttribute('open', '');
    document.body.appendChild(modal);
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
    await nextTick();
    expect(wrapper.find('[data-testid="osnap-popover"]').exists()).toBe(true);
    modal.remove();

    // Tooltip switch emits update:showTooltip
    await popover.get('[data-testid="snap-tooltip-switch"]').setValue(false);
    expect(wrapper.emitted('update:showTooltip')?.[0]).toEqual([false]);

    // Mode toggle emits update:mask
    await popover.get('[data-testid="osnap-mode-endpoint"]').setValue(false);
    expect(wrapper.emitted('update:mask')?.[0]?.[0]).toBe(SNAP_MASK_ALL & ~SNAP_MASK_ENDPOINT);

    // Escape closes popover and restores focus to btn-osnap-settings
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="osnap-popover"]').exists()).toBe(false);
    });
    expect(settingsBtn.attributes('aria-expanded')).toBe('false');
    await nextTick();
    expect(document.activeElement).toBe(settingsBtn.element);

    wrapper.unmount();
  });

  it('F15 & F18: renders compact <=1024px status text and quiet empty-canvas standby state without amber glow', async () => {
    const wrapper = mount(SnapControlCapsule, {
      props: {
        enabled: true,
        mask: SNAP_MASK_ALL,
        aperturePx: 12,
        hasActiveDrawing: true,
      },
    });

    // Active drawing: compact status uses <=1024px breakpoint (max-[1025px]:) and shows 7/7; full shows 已开启 7 项
    const toggleBtn = wrapper.get('[data-testid="btn-osnap-toggle"]');
    expect(toggleBtn.attributes('data-active-tone')).toBe('focus');
    const fullStatus = wrapper.get('[data-testid="osnap-status-text"]');
    const compactStatus = wrapper.get('[data-testid="osnap-status-compact"]');
    expect(fullStatus.text()).toBe('已开启 7 项');
    expect(fullStatus.classes()).toContain('max-[1025px]:hidden');
    expect(compactStatus.text()).toBe('7/7');
    expect(compactStatus.classes()).toContain('max-[1025px]:inline');

    // Disabled with active drawing: compact shows 关
    await wrapper.setProps({ enabled: false });
    expect(fullStatus.text()).toBe('已关闭');
    expect(compactStatus.text()).toBe('关');

    // Empty canvas (!hasActiveDrawing): quiet standby with zero amber focus-accent tone, still pre-toggleable
    await wrapper.setProps({ enabled: true, hasActiveDrawing: false });
    expect(toggleBtn.attributes('data-standby')).toBe('true');
    expect(toggleBtn.attributes('data-active-tone')).toBeUndefined();
    expect(toggleBtn.attributes('aria-pressed')).toBe('true');
    expect(fullStatus.text()).toBe('待机');
    expect(compactStatus.text()).toBe('待机');

    // Opening popover in empty-canvas standby uses full usable viewport height (zero <1200px 236px mail-slot clamp)
    await wrapper.get('[data-testid="btn-osnap-settings"]').trigger('click');
    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="snap-settings-panel"]').exists()).toBe(true);
    });
    const standbyPanel = wrapper.get('[data-testid="snap-settings-panel"]');
    expect(standbyPanel.attributes('data-standby')).toBe('true');
    expect(standbyPanel.classes().join(' ')).toContain(
      'max-h-[min(640px,calc(100dvh-var(--xcad-topbar-offset,60px)-64px))]',
    );
    expect(standbyPanel.classes().join(' ')).not.toContain('max-[1199px]:max-h-');
    expect(standbyPanel.find('[data-testid="osnap-standby-hint"]').exists()).toBe(true);

    // Pre-toggling off in standby confirms 已关闭 / 关 visibly while remaining non-amber
    await wrapper.setProps({ enabled: false, hasActiveDrawing: false });
    expect(toggleBtn.attributes('data-standby')).toBe('true');
    expect(toggleBtn.attributes('data-active-tone')).toBeUndefined();
    expect(fullStatus.text()).toBe('已关闭');
    expect(compactStatus.text()).toBe('关');

    await toggleBtn.trigger('click');
    expect(wrapper.emitted('update:enabled')?.[0]).toEqual([true]);

    wrapper.unmount();
  });

  it('R2 fixes: elevates AppBottomTelemetryBar above z-30 panels while open and lets F3 toggle OSnap when snap-master-switch is focused (even with TextSearchPanel open)', async () => {
    // 1. Standalone AppBottomTelemetryBar elevates z-20 -> z-[35] and protects 390px status-capsule against overflow
    const bar = mount(AppBottomTelemetryBar, {
      props: {
        coordText: 'X 123956.78 · Y 12345.67',
        activeSnapLabel: '中点',
        zoomPercent: 100,
        snapEnabled: true,
        snapMask: SNAP_MASK_ALL,
        snapAperturePx: 12,
      },
      attachTo: document.body,
    });
    const statusCapsule = bar.get('[data-testid="status-capsule"]');
    expect(statusCapsule.classes()).toContain('overflow-hidden');
    expect(statusCapsule.classes()).toContain('min-h-[38px]');
    expect(statusCapsule.classes()).toContain('max-[640px]:min-h-[34px]');
    expect(bar.get('[data-testid="coord-readout"]').classes()).toContain('truncate');
    expect(bar.get('[data-testid="zoom-readout"]').classes()).toContain('shrink-0');
    expect(bar.get('[data-testid="snap-kind-slot"]').classes()).toContain('max-[900px]:hidden');
    const barRoot = bar.get('[data-testid="bottom-status-row"]');
    expect(barRoot.classes()).toContain('z-20');
    await bar.get('[data-testid="btn-osnap-settings"]').trigger('click');
    await vi.waitFor(() => {
      expect(barRoot.classes()).toContain('z-[35]');
    });
    await bar.setProps({ snapSettingsOpen: false });
    expect(barRoot.classes()).toContain('z-20');
    await bar.setProps({ snapSettingsOpen: true });
    expect(barRoot.classes()).toContain('z-[35]');
    bar.unmount();

    // 2. App.vue integration: z-[35] elevation + F3 toggles OSnap when snap-master-switch is focused
    const client = createStubClient();
    const wrapper = mount(App, {
      props: { client, initialView: 'workbench' },
      attachTo: document.body,
    });
    await openStubDrawingInApp(wrapper);
    const statusRow = wrapper.get('[data-testid="bottom-status-row"]');
    const toggleBtn = wrapper.get('[data-testid="btn-osnap-toggle"]');
    expect(statusRow.classes()).toContain('z-20');
    expect(toggleBtn.attributes('aria-pressed')).toBe('true');

    // Open TextSearchPanel alongside osnap-popover to prove F3 inside popover toggles OSnap instead of stepping search
    await wrapper.get('[data-testid="tool-search"]').trigger('click');
    expect(wrapper.find('[data-testid="text-search-panel"]').exists()).toBe(true);

    await wrapper.get('[data-testid="btn-osnap-settings"]').trigger('click');
    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="osnap-popover"]').exists()).toBe(true);
    });
    expect(statusRow.classes()).toContain('z-[35]');

    const masterSwitch = wrapper.get('[data-testid="snap-master-switch"]').element as HTMLInputElement;
    masterSwitch.focus();
    const f3OnSwitch = new KeyboardEvent('keydown', { key: 'F3', bubbles: true, cancelable: true });
    masterSwitch.dispatchEvent(f3OnSwitch);
    await nextTick();
    expect(f3OnSwitch.defaultPrevented).toBe(true);
    expect(toggleBtn.attributes('aria-pressed')).toBe('false');

    // F3 again re-enables OSnap while still focused on snap-master-switch
    masterSwitch.dispatchEvent(new KeyboardEvent('keydown', { key: 'F3', bubbles: true, cancelable: true }));
    await nextTick();
    expect(toggleBtn.attributes('aria-pressed')).toBe('true');

    // Closing popover drops bottom-status-row back to z-20
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="osnap-popover"]').exists()).toBe(false);
    });
    expect(statusRow.classes()).toContain('z-20');

    wrapper.unmount();
    client.dispose();
  });

  it('F1, F2, F19: App.vue keeps Measure/Markup/Layer panels open when opening bottom OSnap popover, unwinds Escape cleanly, and closes popover in 图纸库', async () => {
    const client = createStubClient();
    const wrapper = mount(App, {
      props: { client, initialView: 'workbench' },
      attachTo: document.body,
    });
    // Empty workbench shields bottom-status-row; once a drawing is open, SnapControlCapsule mounts and tool-snap stays absent
    expect(wrapper.find('[data-testid="bottom-status-row"]').exists()).toBe(false);
    await openStubDrawingInApp(wrapper);
    expect(wrapper.get('[data-testid="btn-osnap-toggle"]').attributes('data-standby')).toBeUndefined();
    expect(wrapper.find('[data-testid="tool-snap"]').exists()).toBe(false);

    // 1. Open MeasureToolSubPanel -> open bottom OSnap popover -> MeasureToolSubPanel MUST remain open!
    await wrapper.get('[data-testid="tool-measure"]').trigger('click');
    expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(true);

    const snapSettingsBtn = wrapper.get('[data-testid="btn-osnap-settings"]');
    await snapSettingsBtn.trigger('click');
    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="osnap-popover"]').exists()).toBe(true);
    });
    expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="snap-settings-panel"]').exists()).toBe(true);

    // 2. Escape closes ONLY osnap-popover, leaving MeasureToolSubPanel open and returning focus to btn-osnap-settings
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="osnap-popover"]').exists()).toBe(false);
    });
    expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(true);
    await nextTick();
    expect(document.activeElement).toBe(snapSettingsBtn.element);

    // 3. Open MarkupToolSubPanel -> open bottom OSnap popover -> MarkupToolSubPanel MUST remain open!
    await wrapper.get('[data-testid="tool-markup"]').trigger('click');
    expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(true);
    await snapSettingsBtn.trigger('click');
    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="osnap-popover"]').exists()).toBe(true);
    });
    expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(true);

    // 4. Switching to 图纸库 closes osnap-popover cleanly
    await wrapper.get('[data-testid="nav-tab-library"]').trigger('click');
    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="osnap-popover"]').exists()).toBe(false);
    });

    wrapper.unmount();
    client.dispose();
  });
});
describe('OSnap Impeccable Optimization — PR 2 (F4, F5, F6, F7, F8, F12, F14, F16, F21)', () => {
  beforeEach(() => {
    localStorage.clear();
  });

  it('F4: exports SNAP_MASK_RECOMMENDED (5 precision modes, nearest & quadrant OFF) and initializes App.vue snapMask to 5/7', async () => {
    const recommended = (SnapOverlay as Record<string, unknown>).SNAP_MASK_RECOMMENDED as
      | number
      | undefined;
    expect(recommended).toBe(
      SNAP_MASK_ENDPOINT |
        SNAP_MASK_MIDPOINT |
        SNAP_MASK_INTERSECTION |
        SNAP_MASK_PERPENDICULAR |
        SNAP_MASK_CENTER,
    );
    expect((recommended ?? 0) & SNAP_MASK_NEAREST).toBe(0);
    expect((recommended ?? 0) & SNAP_MASK_QUADRANT).toBe(0);

    const client = createStubClient();
    const wrapper = mount(App, {
      props: { client, initialView: 'workbench' },
      attachTo: document.body,
    });
    await openStubDrawingInApp(wrapper);
    await wrapper.get('[data-testid="btn-osnap-settings"]').trigger('click');
    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="snap-settings-panel"]').exists()).toBe(true);
    });
    expect(wrapper.get('[data-testid="osnap-active-count"]').text()).toBe('已就绪 · 5/7');
    expect((wrapper.get('[data-testid="osnap-mode-endpoint"]').element as HTMLInputElement).checked).toBe(
      true,
    );
    expect((wrapper.get('[data-testid="osnap-mode-nearest"]').element as HTMLInputElement).checked).toBe(
      false,
    );
    expect((wrapper.get('[data-testid="osnap-mode-quadrant"]').element as HTMLInputElement).checked).toBe(
      false,
    );

    wrapper.unmount();
    client.dispose();
  });

  it('F8 & F21: Switch.vue renders cross-browser 34x20 track-and-thumb with >=28px hit target, tone=focus, and full-row labels in SnapSettingsPanel', async () => {
    const sw = mount(Switch, {
      props: { modelValue: true, tone: 'focus' },
      attrs: { 'data-testid': 'test-switch' },
    });
    const input = sw.get('[data-testid="test-switch"]');
    expect(input.attributes('type')).toBe('checkbox');
    expect(input.attributes('role')).toBe('switch');
    expect(input.attributes('aria-checked')).toBe('true');
    const track = sw.get('[data-switch-track="true"]');
    expect(track.classes()).toContain('w-[34px]');
    expect(track.classes()).toContain('h-5');
    expect(track.classes()).toContain('rounded-sm');
    expect(track.classes()).toContain('bg-focus-accent-border');
    expect(track.classes()).toContain('peer-focus-visible:outline-accent');
    expect(track.classes()).toContain('forced-colors:bg-[Highlight]');
    const thumb = sw.get('[data-switch-thumb="true"]');
    expect(thumb.classes()).toContain('forced-colors:bg-[HighlightText]');
    expect(sw.element.className).toContain('min-h-7');

    // Unchecked Switch strengthens border-outline (>=3:1 boundary) and subordinated checked Switch mutes track/thumb
    await sw.setProps({ modelValue: false });
    expect(track.classes()).toContain('border-outline');
    await sw.setProps({ modelValue: true, subordinated: true });
    expect(track.attributes('data-subordinated')).toBe('true');
    expect(track.classes()).toContain('bg-surface-container');
    expect(thumb.classes()).toContain('bg-text-secondary');

    await sw.setProps({ modelValue: true, subordinated: false });
    await input.setValue(false);
    expect(sw.emitted('update:modelValue')).toEqual([[false]]);
    sw.unmount();

    const panel = mount(SnapSettingsPanel, {
      props: {
        open: true,
        embedded: true,
        enabled: true,
        mask: SNAP_MASK_ALL,
        aperturePx: 14,
        showTooltip: true,
      },
    });
    const masterRow = panel.get('[data-testid="snap-master-row"]');
    expect(masterRow.element.tagName).toBe('LABEL');
    expect(masterRow.classes()).toContain('min-h-8');

    const tooltipRow = panel.get('[data-testid="snap-tooltip-row"]');
    expect(tooltipRow.element.tagName).toBe('LABEL');
    expect(tooltipRow.classes()).toContain('min-h-8');

    const slider = panel.get('[data-testid="osnap-aperture-slider"]');
    expect(slider.classes()).toContain('xcad-slider');
    expect(slider.classes()).toContain('min-h-7');
    expect(slider.attributes('data-tone')).toBe('focus');
    expect(slider.attributes('aria-label')).toBeUndefined();
    panel.unmount();
  });

  it('F12, F14 & F16: renders chunked 2-column SVG reticle tile grid, section presets (推荐/全选/清空), 仅 solo, and live aperture preview box', async () => {
    const recommended =
      SNAP_MASK_ENDPOINT |
      SNAP_MASK_MIDPOINT |
      SNAP_MASK_INTERSECTION |
      SNAP_MASK_PERPENDICULAR |
      SNAP_MASK_CENTER;

    const panel = mount(SnapSettingsPanel, {
      props: {
        open: true,
        embedded: true,
        enabled: true,
        mask: recommended,
        aperturePx: 16,
        showTooltip: true,
      },
    });

    // Chunked <=4 groups in 2-column flat tile grid with SVG SnapReticleIcon
    const groups = panel.findAll('[data-testid="osnap-mode-group"]');
    expect(groups.length).toBe(2);
    for (const group of groups) {
      expect(group.attributes('role')).toBe('group');
      expect(group.attributes('aria-labelledby')).toMatch(/^osnap-group-/);
      const tiles = group.findAll('[data-testid^="osnap-tile-"]');
      expect(tiles.length).toBeGreaterThan(0);
      expect(tiles.length).toBeLessThanOrEqual(4);
      const grid = group.get('[data-testid="osnap-mode-grid"]');
      expect(grid.classes()).toContain('grid-cols-2');
      expect(grid.classes()).toContain('max-[360px]:grid-cols-1');
      for (const tile of tiles) {
        expect(tile.find('svg[data-snap-reticle-icon]').exists()).toBe(true);
        expect(tile.classes().join(' ')).not.toContain('shadow-');
        expect(tile.classes()).toContain('has-[input:focus-visible]:outline-accent');
        expect(tile.attributes('title')?.length).toBeGreaterThan(4);
        // Native checkbox role on multi-select tiles (no role="switch")
        expect(tile.get('input[type="checkbox"]').attributes('role')).toBeUndefined();
      }
    }

    // Active amber tile shows consistent non-color checkmark indicator (not hidden)
    const activeEndpointCheck = panel.get(
      '[data-testid="osnap-tile-endpoint"] [data-osnap-armed-indicator="true"]',
    );
    expect(activeEndpointCheck.classes()).toContain('text-focus-accent');
    expect(activeEndpointCheck.classes()).not.toContain('hidden');

    // Touch-safe solo button inside composite toolbar: gates pointer-events when hidden, >=28px target, tabindex=-1 when non-soloed
    const soloCenter = panel.get('[data-testid="btn-osnap-solo-center"]');
    expect(soloCenter.classes()).toContain('min-h-[30px]');
    expect(soloCenter.classes()).toContain('pointer-events-none');
    expect(soloCenter.classes()).toContain('[@media(hover:none)]:opacity-100');
    expect(soloCenter.classes()).toContain('[@media(hover:none)]:pointer-events-auto');
    expect(soloCenter.attributes('tabindex')).toBe('-1');

    // Section-header presets >=28px and disabled when already satisfied
    const recBtn = panel.get('[data-testid="btn-osnap-recommended"]');
    const allBtn = panel.get('[data-testid="btn-osnap-select-all"]');
    const clearBtn = panel.get('[data-testid="btn-osnap-clear-all"]');
    expect(recBtn.classes()).toContain('min-h-7');
    expect(recBtn.attributes('title')).toContain('5 项');
    expect((recBtn.element as HTMLButtonElement).disabled).toBe(true);
    expect((allBtn.element as HTMLButtonElement).disabled).toBe(false);
    expect((clearBtn.element as HTMLButtonElement).disabled).toBe(false);

    // Inline mode description updates on tile focus/hover
    const descBar = panel.get('[data-testid="osnap-mode-description"]');
    expect(descBar.text()).toContain('仅');
    await panel.get('[data-testid="osnap-mode-perpendicular"]').trigger('focus');
    expect(descBar.text()).toContain('垂足');

    // Reversible Solo: "仅" emits single-bit mask, flips to visible "恢复" (aria-pressed=true, tabindex=-1 keeping toolbar 1 Tab stop) + restore banner
    await panel.get('[data-testid="btn-osnap-solo-center"]').trigger('click');
    expect(panel.emitted('update:mask')?.[0]).toEqual([SNAP_MASK_CENTER]);
    await panel.setProps({ mask: SNAP_MASK_CENTER });
    expect(soloCenter.text().trim()).toBe('恢复');
    expect(soloCenter.attributes('aria-pressed')).toBe('true');
    expect(soloCenter.attributes('tabindex')).toBe('-1');
    expect(panel.find('[data-testid="btn-osnap-restore-solo"]').exists()).toBe(true);
    await soloCenter.trigger('click');
    expect(panel.emitted('update:mask')?.[1]).toEqual([recommended]);

    // Live aperture preview frame is 56x56 (w-14 h-14) displaying true 2R x 2R radial aperture box
    const previewWrap = panel.get('[data-testid="osnap-aperture-preview"]');
    expect(previewWrap.classes()).toContain('w-14');
    expect(previewWrap.classes()).toContain('h-14');
    expect(panel.text()).not.toContain('1:2');
    const previewBox = panel.get('[data-testid="osnap-aperture-preview-box"]');
    expect(previewBox.classes()).toContain('border-focus-accent');
    expect(previewBox.find('[data-testid="osnap-aperture-preview-center"]').exists()).toBe(true);
    expect(previewBox.attributes('style')).toContain('width: 32px');
    expect(previewBox.attributes('style')).toContain('height: 32px');
    await panel.setProps({ aperturePx: 24 });
    expect(previewBox.attributes('style')).toContain('width: 48px');
    expect(previewBox.attributes('style')).toContain('height: 48px');

    panel.unmount();
  });

  it('F5 & F6: enforces 0/7 未选模式 non-amber capsule state, F3 OFF subordination, and auto-wake on mode/solo/preset click', async () => {
    // 1. Enabled with 0 modes -> capsule exits amber highlight and displays 未选模式 (compact 0/7)
    const capsule = mount(SnapControlCapsule, {
      props: {
        enabled: true,
        mask: 0,
        aperturePx: 12,
        hasActiveDrawing: true,
      },
    });
    const toggleBtn = capsule.get('[data-testid="btn-osnap-toggle"]');
    expect(toggleBtn.attributes('data-active-tone')).toBeUndefined();
    expect(toggleBtn.attributes('data-empty-mask')).toBe('true');
    expect(toggleBtn.attributes('aria-label')).toBe('对象捕捉 (F3)：未选模式');
    expect(capsule.find('[data-testid="osnap-empty-warning-dot"]').exists()).toBe(true);
    expect(capsule.get('[data-testid="osnap-status-text"]').text()).toBe('未选模式');
    expect(capsule.get('[data-testid="osnap-status-compact"]').text()).toBe('0/7');
    capsule.unmount();

    // 1b. Enabled with 0 modes inside SnapSettingsPanel -> shows warning diagnostic + inline 推荐 action + subordinates slider/tooltip
    const emptyPanel = mount(SnapSettingsPanel, {
      props: {
        open: true,
        embedded: true,
        enabled: true,
        mask: 0,
        aperturePx: 12,
        showTooltip: true,
      },
    });
    const emptyHint = emptyPanel.get('[data-testid="osnap-empty-mask-hint"]');
    expect(emptyHint.classes()).toContain('text-status-warning');
    expect(emptyPanel.find('[data-testid="btn-osnap-empty-recommended"]').exists()).toBe(true);
    expect(emptyPanel.get('[data-testid="osnap-aperture-slider"]').attributes('data-subordinated')).toBe(
      'true',
    );
    expect(
      emptyPanel
        .get('[data-testid="snap-tooltip-row"] [data-switch-track="true"]')
        .attributes('data-subordinated'),
    ).toBe('true');
    const emptyMasterTrack = emptyPanel.get('[data-testid="snap-master-row"] [data-switch-track="true"]');
    expect(emptyMasterTrack.attributes('data-tone')).toBe('accent');
    emptyPanel.unmount();

    // 2. Master OFF -> panel badge shows 已关闭, subordinates dependent controls (slider & tooltip switch), and wakes enabled=true on mode/solo/preset click
    const panel = mount(SnapSettingsPanel, {
      props: {
        open: true,
        embedded: true,
        enabled: false,
        mask: SNAP_MASK_ENDPOINT,
        aperturePx: 12,
        showTooltip: true,
      },
    });
    expect(panel.get('[data-testid="osnap-active-count"]').text()).toBe('已关闭');
    const subordinated = panel.get('[data-osnap-subordinated="true"]');
    // Contrast-safe subordination: zero container opacity-* fade, distinct armed vs unselected tiles, subordinated slider & tooltip switch
    expect(subordinated.classes().join(' ')).not.toMatch(/\bopacity-\d+\b/);
    expect(panel.get('[data-testid="osnap-aperture-slider"]').attributes('data-subordinated')).toBe(
      'true',
    );
    expect(
      panel
        .get('[data-testid="snap-tooltip-row"] [data-switch-track="true"]')
        .attributes('data-subordinated'),
    ).toBe('true');
    const armedTile = panel.get('[data-testid="osnap-tile-endpoint"]');
    const unselectedTile = panel.get('[data-testid="osnap-tile-nearest"]');
    expect(armedTile.classes()).toContain('bg-surface-container');
    expect(armedTile.classes()).toContain('border-outline');
    expect(armedTile.classes()).not.toContain('border-dashed');
    expect(armedTile.find('[data-osnap-armed-indicator="true"]').exists()).toBe(true);
    expect(unselectedTile.classes()).toContain('bg-transparent');
    expect(unselectedTile.classes()).toContain('border-outline');
    expect(unselectedTile.find('[data-osnap-armed-indicator="true"]').exists()).toBe(false);

    // Individual tile checkbox toggle while OFF edits mask orthogonally (stays paused without silently forcing F3 ON)
    await panel.get('[data-testid="osnap-mode-midpoint"]').setValue(true);
    expect(panel.emitted('update:mask')?.[0]).toEqual([SNAP_MASK_ENDPOINT | SNAP_MASK_MIDPOINT]);
    expect(panel.emitted('update:enabled')).toBeUndefined();

    // Clicking "仅" solo while OFF wakes snapping
    await panel.get('[data-testid="btn-osnap-solo-center"]').trigger('click');
    expect(panel.emitted('update:mask')?.[1]).toEqual([SNAP_MASK_CENTER]);
    expect(panel.emitted('update:enabled')?.[0]).toEqual([true]);

    // Clicking "推荐" while OFF wakes snapping
    await panel.get('[data-testid="btn-osnap-recommended"]').trigger('click');
    expect(panel.emitted('update:enabled')?.[1]).toEqual([true]);

    // Clicking "全选" while OFF wakes snapping
    await panel.get('[data-testid="btn-osnap-select-all"]').trigger('click');
    expect(panel.emitted('update:enabled')?.[2]).toEqual([true]);

    panel.unmount();
  });

  it('F7 & #131 carry-forward: strips WASM jargon, folds upcoming capabilities in collapsed <details>, and keeps standby monochrome + search excluded from right-panel shift', async () => {
    const panel = mount(SnapSettingsPanel, {
      props: {
        open: true,
        embedded: true,
        standby: true,
        enabled: true,
        mask: SNAP_MASK_ALL,
        aperturePx: 12,
        showTooltip: true,
      },
    });

    // Zero WASM jargon in visible text or title tooltips
    expect(panel.html()).not.toMatch(/WASM/i);

    // Upcoming capabilities live inside collapsed-by-default <details> with static badges (no opacity-60 double-muting)
    const disclosure = panel.get('[data-testid="osnap-upcoming-disclosure"]');
    expect(disclosure.element.tagName).toBe('DETAILS');
    expect((disclosure.element as HTMLDetailsElement).open).toBe(false);
    expect(disclosure.find('[data-testid="osnap-mode-tangent-disabled"]').exists()).toBe(true);
    expect(disclosure.find('[data-testid="snap-polar-tracking-disabled"]').exists()).toBe(true);
    expect(disclosure.html()).not.toContain('opacity-60');
    expect(disclosure.html()).not.toContain('opacity-65');

    // Standby header & tile icons remain 100% monochrome (zero text-focus-accent amber)
    expect(panel.html()).not.toContain('text-focus-accent');
    expect(panel.html()).not.toContain('bg-focus-accent-surface');

    panel.unmount();

    // #131 carry-forward: App.vue excludes top-left TextSearchPanel from hasRightPanelOpen
    const client = createStubClient();
    const appWrap = mount(App, {
      props: { client, initialView: 'workbench' },
      attachTo: document.body,
    });
    await openStubDrawingInApp(appWrap);
    const barComp = appWrap.findComponent(AppBottomTelemetryBar);
    expect(barComp.props('hasRightPanelOpen')).toBe(false);
    await appWrap.get('[data-testid="tool-search"]').trigger('click');
    expect(barComp.props('hasRightPanelOpen')).toBe(false);
    await appWrap.get('[data-testid="btn-layer-manager"]').trigger('click');
    expect(barComp.props('hasRightPanelOpen')).toBe(true);

    // Gate 5 Fix 3 + R3 Fix 2: On <=640px mobile, mutual exclusion works in both directions
    const origWidth = window.innerWidth;
    try {
      Object.defineProperty(window, 'innerWidth', { configurable: true, value: 390 });
      window.dispatchEvent(new Event('resize'));
      await nextTick();
      expect(appWrap.find('[data-testid="layer-panel"]').exists()).toBe(true);
      await appWrap.get('[data-testid="btn-osnap-settings"]').trigger('click');
      await vi.waitFor(() => {
        expect(appWrap.find('[data-testid="osnap-popover"]').exists()).toBe(true);
      });
      expect(appWrap.find('[data-testid="layer-panel"]').exists()).toBe(false);

      // Opening LayerPanel while osnap-popover is open on <=640px auto-closes osnap-popover
      await appWrap.get('[data-testid="btn-layer-manager"]').trigger('click');
      await vi.waitFor(() => {
        expect(appWrap.find('[data-testid="layer-panel"]').exists()).toBe(true);
        expect(appWrap.find('[data-testid="osnap-popover"]').exists()).toBe(false);
      });
    } finally {
      Object.defineProperty(window, 'innerWidth', { configurable: true, value: origWidth });
      window.dispatchEvent(new Event('resize'));
    }

    appWrap.unmount();
    client.dispose();
  });

  it('R3 fixes: persists preSoloMask across popover close/reopen & solo-to-solo switches, splits forced-colors slider rules, and meets WCAG 1.4.11 >=3:1 outline contrast across all 3 themes', async () => {
    const recommended =
      SNAP_MASK_ENDPOINT |
      SNAP_MASK_MIDPOINT |
      SNAP_MASK_INTERSECTION |
      SNAP_MASK_PERPENDICULAR |
      SNAP_MASK_CENTER;

    // 1. Solo persistence across popover close/reopen AND consecutive solo-to-solo transitions
    const capsule = mount(SnapControlCapsule, {
      props: {
        enabled: true,
        mask: recommended,
        aperturePx: 12,
        hasActiveDrawing: true,
      },
      attachTo: document.body,
    });

    const settingsBtn = capsule.get('[data-testid="btn-osnap-settings"]');
    await settingsBtn.trigger('click');
    await vi.waitFor(() => {
      expect(capsule.find('[data-testid="osnap-popover"]').exists()).toBe(true);
    });

    // Solo Perpendicular (5/7 -> 1/7), then close popover (unmounts SnapSettingsPanel)
    await capsule.get('[data-testid="btn-osnap-solo-perpendicular"]').trigger('click');
    expect(capsule.emitted('update:mask')?.[0]).toEqual([SNAP_MASK_PERPENDICULAR]);
    await capsule.setProps({ mask: SNAP_MASK_PERPENDICULAR });

    await settingsBtn.trigger('click');
    await vi.waitFor(() => {
      expect(capsule.find('[data-testid="osnap-popover"]').exists()).toBe(false);
    });

    // Reopen popover -> Perpendicular still shows "恢复" (preSoloMask preserved!)
    await settingsBtn.trigger('click');
    await vi.waitFor(() => {
      expect(capsule.find('[data-testid="osnap-popover"]').exists()).toBe(true);
    });
    expect(capsule.get('[data-testid="btn-osnap-solo-perpendicular"]').text().trim()).toBe('恢复');

    // Consecutive solo to Center (1/7 -> 1/7) MUST preserve original 5/7 preSoloMask
    await capsule.get('[data-testid="btn-osnap-solo-center"]').trigger('click');
    expect(capsule.emitted('update:mask')?.[1]).toEqual([SNAP_MASK_CENTER]);
    await capsule.setProps({ mask: SNAP_MASK_CENTER });
    const centerSoloBtn = capsule.get('[data-testid="btn-osnap-solo-center"]');
    expect(centerSoloBtn.text().trim()).toBe('恢复');
    await centerSoloBtn.trigger('click');
    expect(capsule.emitted('update:mask')?.[2]).toEqual([recommended]);
    capsule.unmount();

    // 2. foundation.css: split -webkit- and -moz- forced-colors rules + WCAG 1.4.11 >=3:1 --raw-outline-* contrast
    const css = fs.readFileSync(
      path.resolve(import.meta.dirname, 'styles', 'foundation.css'),
      'utf8',
    );
    expect(css).not.toMatch(/::-webkit-slider-[a-z-]+,\s*\n?\s*\.xcad-slider::-moz-range-/);

    const readHex = (name: string): [number, number, number] => {
      const m = css.match(new RegExp(`${name}:\\s*#([0-9a-fA-F]{6})`));
      expect(m, `missing token ${name}`).not.toBeNull();
      const hex = m![1]!;
      return [
        Number.parseInt(hex.slice(0, 2), 16),
        Number.parseInt(hex.slice(2, 4), 16),
        Number.parseInt(hex.slice(4, 6), 16),
      ];
    };
    const readRgbaRgb = (name: string): [number, number, number] => {
      const m = css.match(new RegExp(`${name}:\\s*rgba?\\((\\d+),\\s*(\\d+),\\s*(\\d+)`));
      expect(m, `missing token ${name}`).not.toBeNull();
      return [Number(m![1]), Number(m![2]), Number(m![3])];
    };
    const relLum = ([r, g, b]: [number, number, number]): number => {
      const lin = (c: number) => {
        const s = c / 255;
        return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
      };
      return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
    };
    const contrast = (a: [number, number, number], b: [number, number, number]): number => {
      const la = relLum(a);
      const lb = relLum(b);
      return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05);
    };

    for (const theme of ['light', 'dark', 'gray'] as const) {
      const outline = readHex(`--raw-outline-${theme}`);
      const container = readHex(`--raw-surface-container-${theme}`);
      const elevated = readRgbaRgb(`--raw-surface-elevated-${theme}`);
      expect(contrast(outline, container), `${theme} outline vs surface-container`).toBeGreaterThanOrEqual(
        3.0,
      );
      expect(contrast(outline, elevated), `${theme} outline vs surface-elevated`).toBeGreaterThanOrEqual(
        3.0,
      );
    }

    // Eye-Care Gray focus-accent on composited focus-accent-surface meets >=4.5:1 WCAG AA
    const grayFocus = readHex('--raw-focus-accent-gray');
    const grayElevated = readRgbaRgb('--raw-surface-elevated-gray');
    const grayTintMatch = css.match(
      /--raw-focus-accent-surface-gray:\s*rgba\((\d+),\s*(\d+),\s*(\d+),\s*([0-9.]+)\)/,
    );
    expect(grayTintMatch).not.toBeNull();
    const alpha = Number(grayTintMatch![4]);
    const graySurfaceComp: [number, number, number] = [
      Math.round(Number(grayTintMatch![1]) * alpha + grayElevated[0] * (1 - alpha)),
      Math.round(Number(grayTintMatch![2]) * alpha + grayElevated[1] * (1 - alpha)),
      Math.round(Number(grayTintMatch![3]) * alpha + grayElevated[2] * (1 - alpha)),
    ];
    expect(contrast(grayFocus, graySurfaceComp), 'gray focus-accent on focus surface').toBeGreaterThanOrEqual(
      4.5,
    );
  });

  it('R4 fixes: persists OSnap settings in localStorage, restores mobile MeasureModePanel after popover close, preserves preSoloMask across 图纸库, supports 2D arrow/S/Shift+F3 keys, and undo-clear', async () => {
    // 1. Seed persisted settings in localStorage -> App loads and clamps them cleanly
    localStorage.setItem(
      'xcad-osnap-settings-v1',
      JSON.stringify({ enabled: false, mask: SNAP_MASK_CENTER, aperturePx: 30, showTooltip: false }),
    );
    const client = createStubClient();
    const wrapper = mount(App, {
      props: { client, initialView: 'workbench' },
      attachTo: document.body,
    });
    await openStubDrawingInApp(wrapper);
    expect(wrapper.get('[data-testid="btn-osnap-toggle"]').attributes('aria-pressed')).toBe('false');

    // Shift+F3 toggles osnap-popover when searchPanel is closed
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'F3', shiftKey: true, cancelable: true }));
    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="osnap-popover"]').exists()).toBe(true);
    });
    expect(wrapper.get('[data-testid="osnap-aperture-readout"]').text()).toBe('24 px');

    // Click 推荐 -> wakes enabled=true & persists back to localStorage
    await wrapper.get('[data-testid="btn-osnap-recommended"]').trigger('click');
    await nextTick();
    expect(wrapper.get('[data-testid="btn-osnap-toggle"]').attributes('aria-pressed')).toBe('true');
    const saved = JSON.parse(localStorage.getItem('xcad-osnap-settings-v1') ?? '{}') as Record<
      string,
      unknown
    >;
    expect(saved.enabled).toBe(true);
    expect(saved.aperturePx).toBe(24);

    // 2D ArrowRight moves focus from endpoint -> midpoint, and S key solos midpoint
    const endpointInput = wrapper.get('[data-testid="osnap-mode-endpoint"]');
    (endpointInput.element as HTMLElement).focus();
    await endpointInput.trigger('keydown', { key: 'ArrowRight' });
    expect(document.activeElement).toBe(wrapper.get('[data-testid="osnap-mode-midpoint"]').element);
    await wrapper.get('[data-testid="osnap-mode-midpoint"]').trigger('keydown', { key: 's' });
    await nextTick();
    expect(wrapper.get('[data-testid="osnap-status-text"]').text()).toContain('仅·中点');

    // Switch to 图纸库 and back -> preSoloMask survives in App.vue!
    await wrapper.get('[data-testid="nav-tab-library"]').trigger('click');
    await wrapper.get('[data-testid="nav-tab-workbench"]').trigger('click');
    expect(wrapper.get('[data-testid="osnap-status-text"]').text()).toContain('仅·中点');

    // Open popover -> 恢复先前 restores 5/7; 清空 -> 撤销清空 restores 5/7
    await wrapper.get('[data-testid="btn-osnap-settings"]').trigger('click');
    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="btn-osnap-restore-solo"]').exists()).toBe(true);
    });
    await wrapper.get('[data-testid="btn-osnap-restore-solo"]').trigger('click');
    expect(wrapper.get('[data-testid="osnap-active-count"]').text()).toBe('已就绪 · 5/7');
    await wrapper.get('[data-testid="btn-osnap-clear-all"]').trigger('click');
    expect(wrapper.get('[data-testid="osnap-active-count"]').text()).toBe('0/7');
    await wrapper.get('[data-testid="btn-osnap-restore-clear"]').trigger('click');
    expect(wrapper.get('[data-testid="osnap-active-count"]').text()).toBe('已就绪 · 5/7');
    await wrapper.get('[data-testid="snap-settings-close"]').trigger('click');
    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="osnap-popover"]').exists()).toBe(false);
    });

    // Live region announces F3 changes
    expect(wrapper.get('[data-testid="osnap-live-announcer"]').text()).toContain('对象捕捉已开启');

    // Mobile <=640px: opening osnap-popover displaces MeasureToolSubPanel, closing restores MeasureToolSubPanel
    const origWidth = window.innerWidth;
    try {
      Object.defineProperty(window, 'innerWidth', { configurable: true, value: 390 });
      window.dispatchEvent(new Event('resize'));
      await nextTick();
      await wrapper.get('[data-testid="tool-measure"]').trigger('click');
      expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(true);

      await wrapper.get('[data-testid="btn-osnap-settings"]').trigger('click');
      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="osnap-popover"]').exists()).toBe(true);
      });
      expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(false);

      await wrapper.get('[data-testid="snap-settings-close"]').trigger('click');
      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="osnap-popover"]').exists()).toBe(false);
        expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(true);
      });
    } finally {
      Object.defineProperty(window, 'innerWidth', { configurable: true, value: origWidth });
      window.dispatchEvent(new Event('resize'));
    }

    wrapper.unmount();
    client.dispose();
  });
});

describe('OSnap Impeccable Optimization — PR 3 (F9, F10, F11, F17, F20 + #162 polish)', () => {
  beforeEach(() => {
    localStorage.clear();
  });

  it('F9: keeps canvas snap picking calm in passive Pan mode and wakes only on Measure, Markup, or held Alt (clearing on keyup/blur)', async () => {
    const client = createStubClient();
    const wrapper = mount(App, {
      props: { client, initialView: 'workbench' },
      attachTo: document.body,
    });
    await openStubDrawingInApp(wrapper);

    const reticle = wrapper.get('[data-testid="snap-reticle-canvas"]');
    expect(reticle.attributes('data-snap-picking-active')).toBe('false');

    // Holding Alt wakes temporary snap preview; keyup returns to passive calm
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Alt', cancelable: true }));
    await nextTick();
    expect(reticle.attributes('data-snap-picking-active')).toBe('true');

    window.dispatchEvent(new KeyboardEvent('keyup', { key: 'Alt', cancelable: true }));
    await nextTick();
    expect(reticle.attributes('data-snap-picking-active')).toBe('false');

    // Window blur clears held Alt cleanly
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Alt', cancelable: true }));
    await nextTick();
    expect(reticle.attributes('data-snap-picking-active')).toBe('true');
    window.dispatchEvent(new Event('blur'));
    await nextTick();
    expect(reticle.attributes('data-snap-picking-active')).toBe('false');

    // Measure mode activates picking context; Escape unwinds back to calm Pan
    await wrapper.get('[data-testid="tool-measure"]').trigger('click');
    expect(reticle.attributes('data-snap-picking-active')).toBe('true');
    await wrapper.get('[data-testid="tool-pan"]').trigger('click');
    expect(reticle.attributes('data-snap-picking-active')).toBe('false');

    // Markup mode activates picking context
    await wrapper.get('[data-testid="tool-markup"]').trigger('click');
    expect(reticle.attributes('data-snap-picking-active')).toBe('true');

    wrapper.unmount();
    client.dispose();
  });

  it('F10: reserves stable tabular widths on AppBottomTelemetryBar, leaves snap-kind-slot empty when idle, and pairs SVG reticle icon on snap hit', async () => {
    const bar = mount(AppBottomTelemetryBar, {
      props: {
        coordText: 'X 12.34 · Y 56.78',
        activeSnapLabel: null,
        activeSnapKind: null,
        zoomPercent: 100,
        snapEnabled: true,
        snapMask: SnapOverlay.SNAP_MASK_RECOMMENDED,
        snapAperturePx: 12,
      },
    });

    expect(bar.get('[data-testid="coord-readout"]').classes()).toContain('min-[960px]:min-w-[23ch]');
    expect(bar.get('[data-testid="coord-readout"]').classes()).toContain('min-[1180px]:min-w-[25ch]');
    expect(bar.get('[data-testid="zoom-readout"]').classes()).toContain('min-w-[4.5ch]');
    const slot = bar.get('[data-testid="snap-kind-slot"]');
    expect(slot.classes()).toContain('min-w-[54px]');
    expect(slot.text().trim()).toBe('');
    expect(bar.find('[data-testid="snap-kind-badge"]').exists()).toBe(false);

    await bar.setProps({ activeSnapLabel: '象限点', activeSnapKind: 'quadrant' });
    expect(bar.get('[data-testid="snap-kind-badge"]').text()).toBe('象限点');
    expect(slot.find('svg').exists()).toBe(true);

    // Base point set/clear announces via polite live region, while F3 OFF takes priority when clearing base simultaneously
    await bar.setProps({ hasSnapBasePoint: true });
    expect(bar.get('[data-testid="osnap-live-announcer"]').text()).toContain('已设定垂足参考基准点');
    await bar.setProps({ hasSnapBasePoint: false });
    expect(bar.get('[data-testid="osnap-live-announcer"]').text()).toContain('已清除垂足参考基准点');
    await bar.setProps({ hasSnapBasePoint: true });
    await bar.setProps({ snapEnabled: false, hasSnapBasePoint: false });
    expect(bar.get('[data-testid="osnap-live-announcer"]').text()).toBe('对象捕捉已关闭');

    bar.unmount();
  });

  it('F11 & F17: draws on-screen haloed 基准 badge even with showTooltip=false, suppresses off-screen detached badge, renders calm armed capsule in Pan mode, and exposes closed-capsule 基准 × pill', async () => {
    // 1. Canvas drawSnapReticle renders haloed 基准 label even when showTooltip=false and suppresses off-screen base points
    const fillTexts: string[] = [];
    const roundRadii: number[] = [];
    const mockCtx = {
      save: vi.fn(),
      restore: vi.fn(),
      setTransform: vi.fn(),
      clearRect: vi.fn(),
      scale: vi.fn(),
      beginPath: vi.fn(),
      moveTo: vi.fn(),
      lineTo: vi.fn(),
      arc: vi.fn(),
      rect: vi.fn(),
      closePath: vi.fn(),
      stroke: vi.fn(),
      fill: vi.fn(),
      setLineDash: vi.fn(),
      measureText: (txt: string) => ({ width: txt.length * 8 }),
      fillText: (txt: string) => {
        fillTexts.push(txt);
      },
      roundRect: (_x: number, _y: number, _w: number, _h: number, r: number) => {
        roundRadii.push(r);
      },
      strokeStyle: '',
      fillStyle: '',
      lineWidth: 1,
      globalAlpha: 1,
      lineJoin: 'round',
      lineCap: 'round',
      font: '',
      textAlign: 'left',
      textBaseline: 'middle',
    };
    const canvas = document.createElement('canvas');
    vi.spyOn(canvas, 'getContext').mockReturnValue(mockCtx as unknown as CanvasRenderingContext2D);
    const mockCamera = {
      viewportWidth: 800,
      viewportHeight: 600,
      scale: 1,
      worldToScreen: (wx: number, wy: number): [number, number] => [wx + 100, wy + 100],
    } as unknown as Parameters<typeof SnapOverlay.drawSnapReticle>[1];

    // On-screen basePointWorld draws '基准' with --radius-sm (6) even when hover showTooltip=false
    const drewHit = SnapOverlay.drawSnapReticle(canvas, mockCamera, null, { x: 20, y: 30 }, false);
    expect(drewHit).toBe(false);
    expect(fillTexts).toContain('基准');
    expect(roundRadii.every((r) => r === 6)).toBe(true);

    // Off-screen basePointWorld MUST NOT pin a detached '基准' pill at (12, 12)
    fillTexts.length = 0;
    SnapOverlay.drawSnapReticle(canvas, mockCamera, null, { x: -500, y: -500 }, true);
    expect(fillTexts).not.toContain('基准');

    // 2. Closed SnapControlCapsule: calm armed state in Pan mode (pickingActive=false) -> full Amber in pickingActive=true + 基准 × pill
    const capsule = mount(SnapControlCapsule, {
      props: {
        enabled: true,
        mask: SnapOverlay.SNAP_MASK_RECOMMENDED,
        aperturePx: 12,
        hasActiveDrawing: true,
        pickingActive: false,
        hasBasePoint: true,
      },
    });
    const toggleBtn = capsule.get('[data-testid="btn-osnap-toggle"]');
    expect(toggleBtn.attributes('data-armed-calm')).toBe('true');
    expect(toggleBtn.attributes('data-active-tone')).toBeUndefined();
    expect(capsule.find('[data-testid="osnap-armed-dot"]').exists()).toBe(true);
    expect(capsule.get('[data-testid="osnap-status-text"]').text()).toBe('已就绪 5 项');

    await capsule.setProps({ pickingActive: true });
    expect(toggleBtn.attributes('data-armed-calm')).toBeUndefined();
    expect(toggleBtn.attributes('data-active-tone')).toBe('focus');
    expect(capsule.find('[data-testid="osnap-armed-dot"]').exists()).toBe(false);
    expect(capsule.get('[data-testid="osnap-status-text"]').text()).toBe('已开启 5 项');

    const basePill = capsule.get('[data-testid="btn-osnap-clear-base-pill"]');
    expect(basePill.classes()).toContain('min-h-7');
    expect(basePill.text()).toContain('基准');
    await basePill.trigger('click');
    expect(capsule.emitted('clear-base-point')).toHaveLength(1);
    expect(capsule.get('[data-testid="btn-osnap-settings"]').attributes('aria-keyshortcuts')).toBe(
      'Shift+F3',
    );
    capsule.unmount();
  });

  it('F20 & #162/#172 polish: renders scope subtitle, Shift+F3 header cue, 56x56 2R aperture preview + filled slider, standard Tab + quadrant->nearest wrap, preset focus preservation, preSoloMask persistence, and exact mobile panel restoration', async () => {
    const panel = mount(SnapSettingsPanel, {
      props: {
        open: true,
        embedded: true,
        enabled: false,
        mask: SnapOverlay.SNAP_MASK_RECOMMENDED,
        aperturePx: 16,
        showTooltip: true,
      },
      attachTo: document.body,
    });

    // F20 contextual guidance copy + Shift+F3 header cue
    expect(panel.get('[data-testid="osnap-scope-subtitle"]').text()).toContain('测量、批注与配准');
    expect(panel.get('[data-testid="osnap-perp-hint"]').text()).toContain('测量首点自动作为垂足基准');
    expect(panel.get('[data-testid="osnap-header-shortcut"]').text()).toBe('Shift+F3');

    // Honest 2R x 2R radial aperture preview inside 56x56 (w-14 h-14) well + --slider-pct progress
    const preview = panel.get('[data-testid="osnap-aperture-preview"]');
    expect(preview.classes()).toContain('w-14');
    expect(preview.classes()).toContain('h-14');
    const previewBox = panel.get('[data-testid="osnap-aperture-preview-box"]');
    expect(previewBox.attributes('style')).toContain('width: 32px');
    expect(previewBox.attributes('style')).toContain('height: 32px');
    expect(panel.get('[data-testid="osnap-aperture-slider"]').attributes('style')).toContain(
      '--slider-pct',
    );

    // Unchecking a tile while F3 is OFF does NOT unexpectedly auto-enable OSnap
    await panel.get('[data-testid="osnap-mode-endpoint"]').setValue(false);
    expect(panel.emitted('update:mask')?.[0]).toEqual([
      SnapOverlay.SNAP_MASK_RECOMMENDED & ~SNAP_MASK_ENDPOINT,
    ]);
    expect(panel.emitted('update:enabled')).toBeUndefined();

    // Composite toolbar roving tabindex (1 Tab stop) + 2D Arrow keys (including quadrant -> nearest) + repeat S guard + dblclick 12px reset
    expect(panel.find('[role="toolbar"][aria-label="对象捕捉模式"]').exists()).toBe(true);
    const ep = panel.get('[data-testid="osnap-mode-endpoint"]');
    const inter = panel.get('[data-testid="osnap-mode-intersection"]');
    const quad = panel.get('[data-testid="osnap-mode-quadrant"]');
    const near = panel.get('[data-testid="osnap-mode-nearest"]');
    expect(ep.attributes('tabindex')).toBe('0');
    expect(ep.attributes('aria-keyshortcuts')).toBe('S');
    expect(quad.attributes('tabindex')).toBe('-1');
    (ep.element as HTMLElement).focus();
    await ep.trigger('keydown', { key: 'ArrowDown' });
    expect(document.activeElement).toBe(inter.element);
    expect(inter.attributes('tabindex')).toBe('0');
    expect(ep.attributes('tabindex')).toBe('-1');
    (quad.element as HTMLElement).focus();
    await quad.trigger('keydown', { key: 'ArrowDown' });
    expect(document.activeElement).toBe(near.element);

    // Double-clicking aperture readout resets aperture to default 12 px
    await panel.get('[data-testid="osnap-aperture-readout"]').trigger('dblclick');
    expect(panel.emitted('update:aperturePx')?.[0]).toEqual([12]);

    // Calm armed header badge ("已就绪 · 5/7") + active base-point coords + unchecked 垂足 warning with inline 启用 button
    await panel.setProps({ enabled: true, pickingActive: false, hasBasePoint: true, basePoint: { x: 60, y: 35 } });
    expect(panel.get('[data-testid="osnap-active-count"]').text()).toBe('已就绪 · 5/7');
    expect(panel.get('[data-testid="osnap-perp-hint"]').text()).toContain('(60.0, 35.0)');
    await panel.setProps({ mask: SNAP_MASK_ENDPOINT });
    expect(panel.get('[data-testid="osnap-perp-hint"]').text()).toContain('垂足');
    expect(panel.find('[data-testid="btn-osnap-enable-perp"]').exists()).toBe(true);
    await panel.get('[data-testid="btn-osnap-enable-perp"]').trigger('click');
    const enablePerpEmits = panel.emitted('update:mask') ?? [];
    expect(enablePerpEmits[enablePerpEmits.length - 1]).toEqual([
      SNAP_MASK_ENDPOINT | SNAP_MASK_PERPENDICULAR,
    ]);
    await panel.setProps({ enabled: false, pickingActive: true, hasBasePoint: false, basePoint: null, mask: SnapOverlay.SNAP_MASK_RECOMMENDED });

    // Repeat 'S' keydown is ignored
    const emitsBeforeRepeat = panel.emitted('update:mask')?.length ?? 0;
    await inter.trigger('keydown', { key: 's', repeat: true });
    expect(panel.emitted('update:mask')?.length ?? 0).toBe(emitsBeforeRepeat);

    // Preset click that becomes satisfied must NOT drop focus to document.body
    await panel.setProps({ enabled: true, mask: SNAP_MASK_ENDPOINT });
    const recBtn = panel.get('[data-testid="btn-osnap-recommended"]');
    (recBtn.element as HTMLElement).focus();
    await recBtn.trigger('click');
    await panel.setProps({ mask: SnapOverlay.SNAP_MASK_RECOMMENDED });
    await nextTick();
    expect(document.activeElement).not.toBe(document.body);
    expect(panel.element.contains(document.activeElement)).toBe(true);

    // Clearing while soloed -> 撤销清空 restores BOTH mask and preSoloMask
    await panel.setProps({ mask: SNAP_MASK_CENTER, preSoloMask: SnapOverlay.SNAP_MASK_RECOMMENDED });
    await panel.get('[data-testid="btn-osnap-clear-all"]').trigger('click');
    await panel.setProps({ mask: 0, preSoloMask: null });
    await panel.get('[data-testid="btn-osnap-restore-clear"]').trigger('click');
    const preSoloEmits = panel.emitted('update:preSoloMask') ?? [];
    expect(preSoloEmits[preSoloEmits.length - 1]).toEqual([SnapOverlay.SNAP_MASK_RECOMMENDED]);

    panel.unmount();

    // App.vue: shield M/A/L/B/Z inside osnap-popover, persist preSoloMask in localStorage, and restore ONLY actually-open mobile panel
    localStorage.setItem(
      'xcad-osnap-settings-v1',
      JSON.stringify({
        enabled: true,
        mask: SNAP_MASK_CENTER,
        preSoloMask: SnapOverlay.SNAP_MASK_RECOMMENDED,
        aperturePx: 12,
        showTooltip: true,
      }),
    );
    const client = createStubClient();
    const appWrap = mount(App, {
      props: { client, initialView: 'workbench' },
      attachTo: document.body,
    });
    await openStubDrawingInApp(appWrap);
    expect(appWrap.get('[data-testid="osnap-status-text"]').text()).toContain('仅·圆心');

    await appWrap.get('[data-testid="btn-osnap-settings"]').trigger('click');
    await vi.waitFor(() => {
      expect(appWrap.find('[data-testid="osnap-popover"]').exists()).toBe(true);
    });
    const epInPopover = appWrap.get('[data-testid="osnap-mode-endpoint"]').element as HTMLElement;
    epInPopover.focus();
    epInPopover.dispatchEvent(new KeyboardEvent('keydown', { key: 'm', bubbles: true, cancelable: true }));
    await nextTick();
    expect(appWrap.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(false);

    // Close popover, then verify <760px mobile restoration captures ONLY the actually-open panel
    await appWrap.get('[data-testid="snap-settings-close"]').trigger('click');
    await vi.waitFor(() => {
      expect(appWrap.find('[data-testid="osnap-popover"]').exists()).toBe(false);
    });
    const origWidth = window.innerWidth;
    try {
      Object.defineProperty(window, 'innerWidth', { configurable: true, value: 390 });
      window.dispatchEvent(new Event('resize'));
      await nextTick();
      // Case A: LayerPanel open -> OSnap opens -> LayerPanel closes -> OSnap closes -> LayerPanel restores!
      await appWrap.get('[data-testid="btn-layer-manager"]').trigger('click');
      expect(appWrap.find('[data-testid="layer-panel"]').exists()).toBe(true);
      await appWrap.get('[data-testid="btn-osnap-settings"]').trigger('click');
      await vi.waitFor(() => {
        expect(appWrap.find('[data-testid="osnap-popover"]').exists()).toBe(true);
        expect(appWrap.find('[data-testid="layer-panel"]').exists()).toBe(false);
      });
      await appWrap.get('[data-testid="snap-settings-close"]').trigger('click');
      await vi.waitFor(() => {
        expect(appWrap.find('[data-testid="osnap-popover"]').exists()).toBe(false);
        expect(appWrap.find('[data-testid="layer-panel"]').exists()).toBe(true);
      });
      await appWrap.get('[data-testid="layers-close"]').trigger('click');
      expect(appWrap.find('[data-testid="layer-panel"]').exists()).toBe(false);

      // Case B: Measure active with MeasureToolSubPanel open -> OSnap displaces -> close restores MeasureToolSubPanel
      await appWrap.get('[data-testid="tool-measure"]').trigger('click');
      expect(appWrap.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(true);
      await appWrap.get('[data-testid="btn-osnap-settings"]').trigger('click');
      await vi.waitFor(() => {
        expect(appWrap.find('[data-testid="osnap-popover"]').exists()).toBe(true);
        expect(appWrap.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(false);
      });
      await appWrap.get('[data-testid="snap-settings-close"]').trigger('click');
      await vi.waitFor(() => {
        expect(appWrap.find('[data-testid="osnap-popover"]').exists()).toBe(false);
        expect(appWrap.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(true);
      });

      // Case C: No workbench panel open (user exited measure mode via 平移) -> OSnap opens/closes -> stays null!
      await appWrap.get('[data-testid="tool-pan"]').trigger('click');
      expect(appWrap.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(false);
      await appWrap.get('[data-testid="btn-osnap-settings"]').trigger('click');
      await vi.waitFor(() => {
        expect(appWrap.find('[data-testid="osnap-popover"]').exists()).toBe(true);
      });
      await appWrap.get('[data-testid="snap-settings-close"]').trigger('click');
      await vi.waitFor(() => {
        expect(appWrap.find('[data-testid="osnap-popover"]').exists()).toBe(false);
      });
      expect(appWrap.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(false);

      // Case D: 680px narrow tablet (<760px) closes the 641-899px collision gap by displacing LayerPanel cleanly
      Object.defineProperty(window, 'innerWidth', { configurable: true, value: 680 });
      window.dispatchEvent(new Event('resize'));
      await nextTick();
      await appWrap.get('[data-testid="btn-layer-manager"]').trigger('click');
      expect(appWrap.find('[data-testid="layer-panel"]').exists()).toBe(true);
      await appWrap.get('[data-testid="btn-osnap-settings"]').trigger('click');
      await vi.waitFor(() => {
        expect(appWrap.find('[data-testid="osnap-popover"]').exists()).toBe(true);
        expect(appWrap.find('[data-testid="layer-panel"]').exists()).toBe(false);
      });
      await appWrap.get('[data-testid="snap-settings-close"]').trigger('click');
      await vi.waitFor(() => {
        expect(appWrap.find('[data-testid="osnap-popover"]').exists()).toBe(false);
        expect(appWrap.find('[data-testid="layer-panel"]').exists()).toBe(true);
      });
    } finally {
      Object.defineProperty(window, 'innerWidth', { configurable: true, value: origWidth });
      window.dispatchEvent(new Event('resize'));
    }

    appWrap.unmount();
    client.dispose();
  });

  it('R6 regression fixes: defers <776px outside-pointer panel restore cleanly, suppresses post-capture canvas clicks, elevates 641-899px overlays, and resets lastCompletedSearchKey on scene change', async () => {
    // 1. <776px: Layers -> OSnap -> outside pointerdown/pointerup/click on btn-layer-manager keeps LayerPanel open (no double-toggle close!)
    const client = createStubClient();
    const appWrap = mount(App, {
      props: { client, initialView: 'workbench' },
      attachTo: document.body,
    });
    await openStubDrawingInApp(appWrap);
    const origWidth = window.innerWidth;
    try {
      Object.defineProperty(window, 'innerWidth', { configurable: true, value: 680 });
      window.dispatchEvent(new Event('resize'));
      await nextTick();

      const layerBtn = appWrap.get('[data-testid="btn-layer-manager"]');
      await layerBtn.trigger('click');
      expect(appWrap.find('[data-testid="layer-panel"]').exists()).toBe(true);

      await appWrap.get('[data-testid="btn-osnap-settings"]').trigger('click');
      await vi.waitFor(() => {
        expect(appWrap.find('[data-testid="osnap-popover"]').exists()).toBe(true);
        expect(appWrap.find('[data-testid="layer-panel"]').exists()).toBe(false);
      });

      // Simulate real outside pointerdown -> Reka dismiss -> pointerup -> click on btn-layer-manager
      const layerEl = layerBtn.element as HTMLElement;
      layerEl.dispatchEvent(new Event('pointerdown', { bubbles: true, cancelable: true }));
      const barComp = appWrap.findComponent(AppBottomTelemetryBar);
      barComp.vm.$emit('update:snapSettingsOpen', false);
      await nextTick();
      // Must NOT synchronously reopen LayerPanel before click runs
      expect(appWrap.find('[data-testid="layer-panel"]').exists()).toBe(false);

      layerEl.dispatchEvent(new Event('pointerup', { bubbles: true, cancelable: true }));
      await layerBtn.trigger('click');
      await new Promise((r) => setTimeout(r, 15));
      await nextTick();
      expect(appWrap.find('[data-testid="layer-panel"]').exists()).toBe(true);

      // Conversely, outside pointerdown + pointerup on empty canvas (no panel click) restores LayerPanel after macrotask
      await appWrap.get('[data-testid="btn-osnap-settings"]').trigger('click');
      await vi.waitFor(() => {
        expect(appWrap.find('[data-testid="osnap-popover"]').exists()).toBe(true);
        expect(appWrap.find('[data-testid="layer-panel"]').exists()).toBe(false);
      });
      const canvasEl = appWrap.get('[data-testid="cad-canvas"]').element as HTMLElement;
      canvasEl.dispatchEvent(new Event('pointerdown', { bubbles: true, cancelable: true }));
      barComp.vm.$emit('update:snapSettingsOpen', false);
      await nextTick();
      canvasEl.dispatchEvent(new Event('pointerup', { bubbles: true, cancelable: true }));
      await new Promise((r) => setTimeout(r, 15));
      await nextTick();
      expect(appWrap.find('[data-testid="layer-panel"]').exists()).toBe(true);
      // Touch ordering on <776px: pointerdown -> pointerup -> dismiss during click (empty canvas tap restores LayerPanel!)
      await appWrap.get('[data-testid="btn-osnap-settings"]').trigger('click');
      await vi.waitFor(() => {
        expect(appWrap.find('[data-testid="osnap-popover"]').exists()).toBe(true);
        expect(appWrap.find('[data-testid="layer-panel"]').exists()).toBe(false);
      });
      canvasEl.dispatchEvent(new Event('pointerdown', { bubbles: true, cancelable: true }));
      canvasEl.dispatchEvent(new Event('pointerup', { bubbles: true, cancelable: true }));
      // Reka UI touch dismissal fires during click AFTER pointerup has already fired
      barComp.vm.$emit('update:snapSettingsOpen', false);
      await nextTick();
      await new Promise((r) => setTimeout(r, 15));
      await nextTick();
      expect(appWrap.find('[data-testid="layer-panel"]').exists()).toBe(true);

      // Touch ordering on <776px tapping btn-layer-manager: pointerdown -> pointerup -> dismiss + click keeps LayerPanel open!
      await appWrap.get('[data-testid="btn-osnap-settings"]').trigger('click');
      await vi.waitFor(() => {
        expect(appWrap.find('[data-testid="osnap-popover"]').exists()).toBe(true);
        expect(appWrap.find('[data-testid="layer-panel"]').exists()).toBe(false);
      });
      layerEl.dispatchEvent(new Event('pointerdown', { bubbles: true, cancelable: true }));
      layerEl.dispatchEvent(new Event('pointerup', { bubbles: true, cancelable: true }));
      barComp.vm.$emit('update:snapSettingsOpen', false);
      await layerBtn.trigger('click');
      await new Promise((r) => setTimeout(r, 15));
      await nextTick();
      expect(appWrap.find('[data-testid="layer-panel"]').exists()).toBe(true);

      // Alt + dblclick on cad-canvas is intercepted cleanly (ev.preventDefault()) so rapid Alt+Click base edits never commit drafts
      const altDbl = new MouseEvent('dblclick', { altKey: true, bubbles: true, cancelable: true });
      canvasEl.dispatchEvent(altDbl);
      expect(altDbl.defaultPrevented).toBe(true);
    } finally {
      Object.defineProperty(window, 'innerWidth', { configurable: true, value: origWidth });
      window.dispatchEvent(new Event('resize'));
    }
    appWrap.unmount();
    client.dispose();

    // 2. Narrow-tablet 640-900px contiguous Tailwind v4 clearance: AppBottomTelemetryBar scopes minimap shift to min-[900px] and uses max-[1024px]:hidden
    const bar = mount(AppBottomTelemetryBar, {
      props: {
        coordText: 'X 100.00 · Y 200.00',
        spaceBadge: '模型 WCS',
        layoutName: 'Model',
        zoomPercent: 100,
        snapEnabled: true,
        snapMask: SnapOverlay.SNAP_MASK_RECOMMENDED,
        snapAperturePx: 12,
        minimapVisible: true,
      },
    });
    expect(bar.get('[data-testid="bottom-status-row"]').classes()).toContain(
      'min-[1280px]:max-w-[calc(100vw-432px)]',
    );
    expect(bar.get('[data-testid="prim-readout"]').classes()).toContain('max-[1400px]:hidden');
    expect(bar.get('[data-testid="tile-progress-readout"]').classes()).toContain(
      'max-[1400px]:hidden',
    );
    expect(bar.get('[data-testid="coord-readout"]').classes()).toContain('min-[640px]:min-w-[14ch]');
    expect(bar.get('[data-testid="layout-readout"]').classes()).toContain('max-[1024px]:hidden');
    // Reserved fixed-width compact snap icon slot on 480-900px (0px jitter when snap hits)
    const mobileSlot = bar.get('[data-testid="snap-kind-mobile-slot"]');
    expect(mobileSlot.classes()).toContain('min-[480px]:max-[900px]:inline-flex');
    expect(mobileSlot.classes()).toContain('w-3.5');
    expect(mobileSlot.find('[data-testid="snap-kind-mobile-icon"]').exists()).toBe(false);
    await bar.setProps({ activeSnapKind: 'endpoint', activeSnapLabel: '端点' });
    expect(mobileSlot.find('[data-testid="snap-kind-mobile-icon"]').exists()).toBe(true);
    bar.unmount();

    // 2b. SnapSettingsPanel single-column grid matches window.innerWidth < 360 (max-[360px]) and renders formatted basePointText
    const panel = mount(SnapSettingsPanel, {
      props: {
        open: true,
        embedded: true,
        enabled: true,
        mask: SnapOverlay.SNAP_MASK_RECOMMENDED,
        aperturePx: 12,
        hasBasePoint: true,
        basePoint: { x: 1, y: 2 },
        basePointText: '(120.00, 45.50) mm',
      },
    });
    expect(panel.get('[data-testid="osnap-mode-grid"]').classes()).toContain('max-[360px]:grid-cols-1');
    expect(panel.get('[data-testid="osnap-perp-hint"]').text()).toContain('(120.00, 45.50) mm');
    panel.unmount();

    // 3. Verify App.vue guards: suppressNextCanvasClick survives lostpointercapture (only reset on pointercancel), Alt+dblclick guard, lastCompletedSearchKey reset, mode-exit displaced cleanup, & modal-retained displaced panel restore
    const appSrc = fs.readFileSync(path.resolve(import.meta.dirname, 'App.vue'), 'utf8');
    expect(appSrc).toContain('let suppressNextCanvasClick = false;');
    expect(appSrc).toMatch(/function handleCanvasClick[\s\S]*?if \(suppressNextCanvasClick\) \{\s*suppressNextCanvasClick = false;\s*return;\s*\}/);
    expect(appSrc).toMatch(/function handleCanvasPointerCancel[\s\S]*?if \(ev\.type === 'pointercancel'\) \{\s*suppressNextCanvasClick = false;\s*\}/);
    expect(appSrc).toMatch(/function handleCanvasDoubleClick[\s\S]*?if \(ev\.altKey && snapEnabled\.value && !twoPointCalActive\.value\) \{\s*ev\.preventDefault\(\);\s*return;\s*\}/);
    expect(appSrc).toMatch(/hit\.hitType === 'grip'[\s\S]*?suppressNextCanvasClick = true;/);
    expect(appSrc).toMatch(/function resetSearchForSceneChange\(\): void \{[\s\S]*?lastCompletedSearchKey = '';/);
    expect(appSrc).toMatch(/function handleExitCompareOverlay\(\): void \{[\s\S]*?clearMobileDisplacedIf\('compare'\);/);
    expect(appSrc).toMatch(/function exitMeasureMode\(\): void \{[\s\S]*?clearMobileDisplacedIf\('measure'\);/);
    expect(appSrc).toMatch(/function exitMarkupMode\(\): void \{[\s\S]*?clearMobileDisplacedIf\('markup'\);/);
    expect(appSrc).toMatch(/watch\(\s*\[\s*printDialogOpen,\s*uploadDialogOpen,\s*measureCalibrationOpen,\s*clearMarkupsDialogOpen,\s*printCropActive,\s*inlineMarkupEditor,?\s*\]/);
    expect(appSrc).toContain('function setSnapBase(pt: WorldCoords | null, space: MeasureSpaceDescriptor | null = null): void {');
    expect(appSrc).toContain('function evictSearchIndexKey(key: string): void {');
    expect(appSrc).toContain('function dismissNarrowSnapPopoverOnCapture(): void {');
    expect(appSrc).toContain('!searchIndexLoadedKeys.has(activeSceneKey.value ?? \'\')');
    expect(appSrc).toContain('const snapBaseSpace = ref<MeasureSpaceDescriptor | null>(null);');
    expect(appSrc).toMatch(/snapBaseSpace\.value \?\?\s*draftSpace\.value \?\?/);
    expect(appSrc).toMatch(/!\(ev\.altKey && snapEnabled\.value && !twoPointCalActive\.value\) &&\s*selectedMarkupId\.value/);
    expect(appSrc).toMatch(/if \(pts\.length >= 2 && markupDraftAnchor\.value\) \{[\s\S]*?\} else \{[\s\S]*?suppressNextCanvasClick = false;/);

    // 4. Verify Round 13 fixes: perpendicular dashed guide drawn BEFORE '基准' badge, right-panel minimap height reservation, TextSearchPanel suppressOpenFocus, and Measure/Markup preserveCollapsedOnOpen
    const drawOrder: string[] = [];
    const orderCtx = {
      save: vi.fn(),
      restore: vi.fn(),
      setTransform: vi.fn(),
      clearRect: vi.fn(),
      scale: vi.fn(),
      beginPath: vi.fn(),
      moveTo: vi.fn(),
      lineTo: vi.fn(),
      arc: vi.fn(),
      rect: vi.fn(),
      closePath: vi.fn(),
      stroke: vi.fn(),
      fill: vi.fn(),
      setLineDash: (segs: number[]) => {
        if (segs.length > 0) drawOrder.push('perp-dash');
      },
      measureText: (txt: string) => ({ width: txt.length * 8 }),
      fillText: (txt: string) => {
        drawOrder.push(`text:${txt}`);
      },
      roundRect: vi.fn(),
      strokeStyle: '',
      fillStyle: '',
      lineWidth: 1,
      globalAlpha: 1,
      lineJoin: 'miter',
      miterLimit: 4,
      lineCap: 'square',
      font: '',
      textAlign: 'left',
      textBaseline: 'middle',
    };
    const orderCanvas = document.createElement('canvas');
    vi.spyOn(orderCanvas, 'getContext').mockReturnValue(
      orderCtx as unknown as CanvasRenderingContext2D,
    );
    const orderCam = {
      viewportWidth: 800,
      viewportHeight: 600,
      scale: 1,
      worldToScreen: (wx: number, wy: number): [number, number] => [wx + 100, wy + 100],
    } as unknown as Parameters<typeof SnapOverlay.drawSnapReticle>[1];
    SnapOverlay.drawSnapReticle(
      orderCanvas,
      orderCam,
      { kind: 'perpendicular', x: 60, y: 0, viewportId: null, distPx: 1, entityId: 1 } as never,
      { x: 20, y: 30 },
      true,
    );
    expect(drawOrder.indexOf('perp-dash')).toBeGreaterThanOrEqual(0);
    expect(drawOrder.indexOf('text:基准')).toBeGreaterThan(drawOrder.indexOf('perp-dash'));

    expect(appSrc).toContain(':suppress-open-focus="restoringDisplacedSearchFocusSuppress"');
    expect(appSrc).toContain('mobileDisplacedMeasureSubPanel');
    expect(appSrc).toContain('mobileDisplacedMarkupSubPanel');
    const measureLedgerSrc = fs.readFileSync(
      path.resolve(import.meta.dirname, 'components', 'MeasureLedgerPanel.vue'),
      'utf8',
    );
    expect(measureLedgerSrc).toContain(
      'min-[860px]:max-[1280px]:max-h-[min(560px,calc(100vh-var(--xcad-topbar-offset,60px)-214px))]',
    );
    const searchPanelSrc = fs.readFileSync(
      path.resolve(import.meta.dirname, 'components', 'TextSearchPanel.vue'),
      'utf8',
    );
    expect(searchPanelSrc).toContain('if (!isOpen || props.suppressOpenFocus) return;');
  });
});
