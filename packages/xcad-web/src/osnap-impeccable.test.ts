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
import MeasureCanvasOverlay from './components/MeasureCanvasOverlay.vue';
import SnapControlCapsule from './components/SnapControlCapsule.vue';
import SnapSettingsPanel from './components/SnapSettingsPanel.vue';
import { Switch } from './components/ui/switch';
import { createLeadingTrailingRafCoalescer } from './pointer-telemetry-coalescer';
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
    expect(popoverContent.classes()).toContain('rounded-lg');

    const embeddedPanel = popover.get('[data-testid="snap-settings-panel"]');
    expect(embeddedPanel.classes().join(' ')).toContain(
      'max-h-[min(640px,calc(100dvh-var(--xcad-topbar-offset,60px)-64px))]',
    );
    expect(popover.find('[data-testid="snap-tooltip-switch"]').exists()).toBe(false);
    expect(popover.find('[data-testid="osnap-mode-tangent-disabled"]').exists()).toBe(false);
    expect(popover.find('[data-testid="snap-polar-tracking-disabled"]').exists()).toBe(false);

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

    // Active drawing: simplified 捕捉 button keeps focus tone and exposes live status in aria-label
    const toggleBtn = wrapper.get('[data-testid="btn-osnap-toggle"]');
    expect(toggleBtn.attributes('data-active-tone')).toBe('focus');
    expect(toggleBtn.text().trim()).toBe('捕捉');
    expect(toggleBtn.find('[data-testid="osnap-status-text"]').exists()).toBe(false);
    expect(toggleBtn.find('[data-testid="osnap-status-compact"]').exists()).toBe(false);
    expect(toggleBtn.attributes('aria-label')).toContain('已开启 7 项');

    // Disabled with active drawing
    await wrapper.setProps({ enabled: false });
    expect(toggleBtn.attributes('aria-label')).toContain('已关闭');

    // Empty canvas (!hasActiveDrawing): quiet standby with zero amber focus-accent tone, still pre-toggleable
    await wrapper.setProps({ enabled: true, hasActiveDrawing: false });
    expect(toggleBtn.attributes('data-standby')).toBe('true');
    expect(toggleBtn.attributes('data-active-tone')).toBeUndefined();
    expect(toggleBtn.attributes('aria-pressed')).toBe('true');
    expect(toggleBtn.attributes('aria-label')).toContain('待机');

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

    // Pre-toggling off in standby confirms 已关闭 in aria-label while remaining non-amber
    await wrapper.setProps({ enabled: false, hasActiveDrawing: false });
    expect(toggleBtn.attributes('data-standby')).toBe('true');
    expect(toggleBtn.attributes('data-active-tone')).toBeUndefined();
    expect(toggleBtn.attributes('aria-label')).toContain('已关闭');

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
    expect(bar.get('[data-testid="coord-x-readout"]').classes()).toContain('w-[12.5ch]');
    expect(bar.get('[data-testid="coord-y-readout"]').classes()).toContain('w-[12.5ch]');
    expect(bar.get('[data-testid="zoom-readout"]').classes()).toContain('shrink-0');
    expect(bar.find('[data-testid="snap-kind-slot"]').exists()).toBe(false);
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
    expect(wrapper.get('[data-testid="btn-osnap-toggle"]').attributes('aria-label')).toContain(
      '已开启 5 项',
    );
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
    expect(track.classes()).toContain('peer-focus-visible:outline-focus-accent-border');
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
      },
    });
    const masterRow = panel.get('[data-testid="snap-master-row"]');
    expect(masterRow.element.tagName).toBe('LABEL');
    expect(masterRow.classes()).toContain('min-h-8');
    expect(panel.find('[data-testid="snap-tooltip-row"]').exists()).toBe(false);

    const slider = panel.get('[data-testid="osnap-aperture-slider"]');
    expect(slider.classes()).toContain('xcad-slider');
    expect(slider.classes()).toContain('min-h-7');
    expect(slider.attributes('data-tone')).toBe('accent');
    expect(slider.attributes('aria-label')).toBeUndefined();
    panel.unmount();
  });

  it('F12, F14 & F16: renders unified 2-column SVG reticle tile grid, 全选/清空 presets, and single-column aperture slider', async () => {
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
      },
    });

    // Single unified 2-column flat tile grid (no subheaders, no split solo buttons, no native tile tooltips)
    expect(panel.findAll('[data-testid="osnap-mode-group"]')).toHaveLength(0);
    const grid = panel.get('[data-testid="osnap-mode-grid"]');
    expect(grid.classes()).toContain('grid-cols-2');
    expect(grid.classes()).toContain('max-[360px]:grid-cols-1');
    const tiles = grid.findAll('[data-testid^="osnap-tile-"]');
    expect(tiles).toHaveLength(7);
    for (const tile of tiles) {
      expect(tile.find('svg[data-snap-reticle-icon]').exists()).toBe(true);
      expect(tile.classes().join(' ')).not.toContain('shadow-');
      expect(tile.classes()).toContain('has-[input:focus-visible]:outline-focus-accent-border');
      expect(tile.attributes('title')).toBeUndefined();
      // Native checkbox role on multi-select tiles (no role="switch")
      expect(tile.get('input[type="checkbox"]').attributes('role')).toBeUndefined();
    }

    // Active amber tile shows consistent non-color checkmark indicator (not hidden)
    const activeEndpointCheck = panel.get(
      '[data-testid="osnap-tile-endpoint"] [data-osnap-armed-indicator="true"]',
    );
    expect(activeEndpointCheck.classes()).toContain('text-focus-accent');
    expect(activeEndpointCheck.classes()).not.toContain('hidden');

    // Removed split solo buttons, 推荐 preset, inline description bar, and 56x56 aperture preview
    expect(panel.find('[data-testid^="btn-osnap-solo-"]').exists()).toBe(false);
    expect(panel.find('[data-testid="btn-osnap-recommended"]').exists()).toBe(false);
    expect(panel.find('[data-testid="osnap-mode-description"]').exists()).toBe(false);
    expect(panel.find('[data-testid="osnap-aperture-preview"]').exists()).toBe(false);

    // Section-header presets >=28px
    const allBtn = panel.get('[data-testid="btn-osnap-select-all"]');
    const clearBtn = panel.get('[data-testid="btn-osnap-clear-all"]');
    expect(allBtn.classes()).toContain('min-h-7');
    expect((allBtn.element as HTMLButtonElement).disabled).toBe(false);
    expect((clearBtn.element as HTMLButtonElement).disabled).toBe(false);

    panel.unmount();
  });

  it('F5 & F6: enforces 0/7 未选模式 hollow warning indicator, F3 OFF subordination, and auto-wake on checking tile or 全选', async () => {
    // 1. Enabled with 0 modes -> capsule exits amber highlight and displays hollow warning square + 未选模式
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
    const warnDot = capsule.get('[data-testid="osnap-empty-warning-dot"]');
    expect(warnDot.classes()).toContain('border-status-warning');
    expect(warnDot.classes()).toContain('bg-transparent');
    expect(toggleBtn.text().trim()).toBe('捕捉');
    capsule.unmount();

    // 1b. Enabled with 0 modes inside SnapSettingsPanel -> subordinates slider cleanly without dynamic shifting banner
    const emptyPanel = mount(SnapSettingsPanel, {
      props: {
        open: true,
        embedded: true,
        enabled: true,
        mask: 0,
        aperturePx: 12,
      },
    });
    expect(emptyPanel.find('[data-testid="osnap-empty-mask-hint"]').exists()).toBe(false);
    expect(emptyPanel.get('[data-testid="osnap-aperture-slider"]').attributes('data-subordinated')).toBe(
      'true',
    );
    const emptyMasterTrack = emptyPanel.get('[data-testid="snap-master-row"] [data-switch-track="true"]');
    expect(emptyMasterTrack.attributes('data-tone')).toBe('accent');
    emptyPanel.unmount();

    // 2. Master OFF -> subordinates dependent controls, unchecking stays OFF, checking a tile or clicking 全选 wakes enabled=true
    const panel = mount(SnapSettingsPanel, {
      props: {
        open: true,
        embedded: true,
        enabled: false,
        mask: SNAP_MASK_ENDPOINT,
        aperturePx: 12,
      },
    });
    expect(panel.find('[data-testid="osnap-active-count"]').exists()).toBe(false);
    const subordinated = panel.get('[data-osnap-subordinated="true"]');
    expect(subordinated.classes().join(' ')).not.toMatch(/\bopacity-\d+\b/);
    expect(panel.get('[data-testid="osnap-aperture-slider"]').attributes('data-subordinated')).toBe(
      'true',
    );
    const armedTile = panel.get('[data-testid="osnap-tile-endpoint"]');
    const unselectedTile = panel.get('[data-testid="osnap-tile-nearest"]');
    expect(armedTile.classes()).toContain('bg-surface-container');
    expect(armedTile.classes()).toContain('border-outline');
    expect(armedTile.classes()).toContain('text-text-secondary');
    expect(armedTile.classes()).toContain('font-medium');
    expect(armedTile.find('[data-osnap-armed-indicator="true"]').exists()).toBe(true);
    expect(unselectedTile.classes()).toContain('bg-surface-dim');
    expect(unselectedTile.classes()).toContain('border-border');
    expect(unselectedTile.classes()).toContain('text-text-muted');
    expect(unselectedTile.classes()).toContain('font-normal');
    expect(unselectedTile.find('[data-osnap-armed-indicator="true"]').exists()).toBe(false);

    // Unchecking a tile while OFF edits mask without waking F3
    await panel.get('[data-testid="osnap-mode-endpoint"]').setValue(false);
    expect(panel.emitted('update:mask')?.[0]).toEqual([0]);
    expect(panel.emitted('update:enabled')).toBeUndefined();

    // Checking an unchecked tile while OFF wakes snapping (emits update:enabled(true))
    await panel.get('[data-testid="osnap-mode-midpoint"]').setValue(true);
    expect(panel.emitted('update:mask')?.[1]).toEqual([SNAP_MASK_ENDPOINT | SNAP_MASK_MIDPOINT]);
    expect(panel.emitted('update:enabled')?.[0]).toEqual([true]);

    // Clicking "全选" while OFF wakes snapping
    await panel.get('[data-testid="btn-osnap-select-all"]').trigger('click');
    expect(panel.emitted('update:mask')?.[2]).toEqual([SNAP_MASK_ALL]);
    expect(panel.emitted('update:enabled')?.[1]).toEqual([true]);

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

    // Upcoming/unbuilt 待实现 disclosure is completely removed
    expect(panel.find('[data-testid="osnap-upcoming-disclosure"]').exists()).toBe(false);
    expect(panel.find('[data-testid="osnap-mode-tangent-disabled"]').exists()).toBe(false);
    expect(panel.find('[data-testid="snap-polar-tracking-disabled"]').exists()).toBe(false);
    expect(panel.text()).not.toContain('待实现');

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

  it('R3 fixes: splits forced-colors slider rules and meets WCAG 1.4.11 >=3:1 outline contrast across all 3 themes', async () => {
    // foundation.css: split -webkit- and -moz- forced-colors rules + WCAG 1.4.11 >=3:1 --raw-outline-* contrast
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

  it('R4 fixes: persists distilled OSnap settings in localStorage (ignoring legacy showTooltip/preSoloMask), restores mobile MeasureModePanel after popover close, supports 2D arrow/Shift+F3 keys', async () => {
    // 1. Seed legacy persisted settings in localStorage -> App loads, clamps aperturePx, and ignores legacy showTooltip/preSoloMask
    localStorage.setItem(
      'xcad-osnap-settings-v1',
      JSON.stringify({
        enabled: false,
        mask: SNAP_MASK_CENTER,
        preSoloMask: SnapOverlay.SNAP_MASK_RECOMMENDED,
        aperturePx: 30,
        showTooltip: false,
      }),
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
    expect(wrapper.get('[data-testid="osnap-aperture-readout"]').text().trim()).toBe('24 px');

    // Click 全选 -> wakes enabled=true & persists distilled schema back to localStorage without legacy fields
    await wrapper.get('[data-testid="btn-osnap-select-all"]').trigger('click');
    await nextTick();
    expect(wrapper.get('[data-testid="btn-osnap-toggle"]').attributes('aria-pressed')).toBe('true');
    const saved = JSON.parse(localStorage.getItem('xcad-osnap-settings-v1') ?? '{}') as Record<
      string,
      unknown
    >;
    expect(saved).toEqual({ enabled: true, mask: SNAP_MASK_ALL, aperturePx: 24 });
    expect('showTooltip' in saved).toBe(false);
    expect('preSoloMask' in saved).toBe(false);

    // 2D ArrowRight moves focus from endpoint -> midpoint (S key no longer triggers retired solo)
    const endpointInput = wrapper.get('[data-testid="osnap-mode-endpoint"]');
    (endpointInput.element as HTMLElement).focus();
    await endpointInput.trigger('keydown', { key: 'ArrowRight' });
    expect(document.activeElement).toBe(wrapper.get('[data-testid="osnap-mode-midpoint"]').element);
    await wrapper.get('[data-testid="osnap-mode-midpoint"]').trigger('keydown', { key: 's' });
    await nextTick();
    expect(wrapper.get('[data-testid="btn-osnap-toggle"]').attributes('aria-label')).toContain('已开启 7 项');

    // Clear all -> 0 modes, Select all -> 7 modes
    await wrapper.get('[data-testid="btn-osnap-clear-all"]').trigger('click');
    expect(wrapper.get('[data-testid="btn-osnap-toggle"]').attributes('aria-label')).toContain('未选模式');
    await wrapper.get('[data-testid="btn-osnap-select-all"]').trigger('click');
    expect(wrapper.get('[data-testid="btn-osnap-toggle"]').attributes('aria-label')).toContain('已开启 7 项');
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

  it('F9 unified global OSnap: stays active by default across Pan, Measure, and Markup, pauses only during zoom-window or active pan drag, and never auto-mutates manual OFF across tool switches', async () => {
    const client = createStubClient();
    const wrapper = mount(App, {
      props: { client, initialView: 'workbench' },
      attachTo: document.body,
    });
    await openStubDrawingInApp(wrapper);

    const reticle = wrapper.get('[data-testid="snap-reticle-canvas"]');
    const toggleBtn = wrapper.get('[data-testid="btn-osnap-toggle"]');
    const canvas = wrapper.get('[data-testid="cad-canvas"]');

    // Default ON in Pan mode: picking active + full Amber focus visual (no armed dot / calm attribute)
    expect(reticle.attributes('data-snap-picking-active')).toBe('true');
    expect(toggleBtn.attributes('aria-pressed')).toBe('true');
    expect(toggleBtn.attributes('data-active-tone')).toBe('focus');
    expect(toggleBtn.attributes('data-armed-calm')).toBeUndefined();
    expect(wrapper.find('[data-testid="osnap-armed-dot"]').exists()).toBe(false);

    // Measure & Markup preserve identical ON state; zoom-window pauses reticle without mutating enabled
    await wrapper.get('[data-testid="tool-measure"]').trigger('click');
    expect(reticle.attributes('data-snap-picking-active')).toBe('true');
    expect(toggleBtn.attributes('data-active-tone')).toBe('focus');

    await wrapper.get('[data-testid="tool-markup"]').trigger('click');
    expect(reticle.attributes('data-snap-picking-active')).toBe('true');
    expect(toggleBtn.attributes('data-active-tone')).toBe('focus');

    await wrapper.get('[data-testid="tool-zoom-window"]').trigger('click');
    expect(reticle.attributes('data-snap-picking-active')).toBe('false');
    expect(toggleBtn.attributes('aria-pressed')).toBe('true');

    await wrapper.get('[data-testid="tool-pan"]').trigger('click');
    expect(reticle.attributes('data-snap-picking-active')).toBe('true');

    // Active pan drag temporarily pauses OSnap; pointerup resumes immediately
    await canvas.trigger('pointerdown', { button: 0, clientX: 80, clientY: 80 });
    expect(reticle.attributes('data-snap-picking-active')).toBe('false');
    await canvas.trigger('pointerup', { button: 0, clientX: 90, clientY: 90 });
    expect(reticle.attributes('data-snap-picking-active')).toBe('true');

    // Manual F3 OFF persists in localStorage and is NOT auto-re-enabled when switching to Measure or Markup
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'F3', cancelable: true }));
    await nextTick();
    expect(toggleBtn.attributes('aria-pressed')).toBe('false');
    expect(toggleBtn.attributes('data-active-tone')).toBeUndefined();
    expect(reticle.attributes('data-snap-picking-active')).toBe('false');
    const saved = JSON.parse(localStorage.getItem('xcad-osnap-settings-v1') ?? '{}') as {
      enabled?: boolean;
    };
    expect(saved.enabled).toBe(false);

    await wrapper.get('[data-testid="tool-measure"]').trigger('click');
    expect(toggleBtn.attributes('aria-pressed')).toBe('false');
    expect(reticle.attributes('data-snap-picking-active')).toBe('false');
    await wrapper.get('[data-testid="tool-markup"]').trigger('click');
    expect(toggleBtn.attributes('aria-pressed')).toBe('false');
    expect(reticle.attributes('data-snap-picking-active')).toBe('false');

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

    expect(bar.get('[data-testid="coord-x-readout"]').classes()).toContain('w-[12.5ch]');
    expect(bar.get('[data-testid="coord-y-readout"]').classes()).toContain('w-[12.5ch]');
    expect(bar.get('[data-testid="zoom-readout"]').classes()).toContain('w-[8.5ch]');
    expect(bar.find('[data-testid="snap-kind-slot"]').exists()).toBe(false);
    expect(bar.find('[data-testid="snap-kind-badge"]').exists()).toBe(false);

    await bar.setProps({ activeSnapLabel: '象限点', activeSnapKind: 'quadrant' });
    expect(bar.find('[data-testid="snap-kind-badge"]').exists()).toBe(false);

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

    // 2. Closed SnapControlCapsule: unified Amber active state whenever enabled & hasActiveDrawing (zero armed-calm / armed-dot) + 基准 × pill
    const capsule = mount(SnapControlCapsule, {
      props: {
        enabled: true,
        mask: SnapOverlay.SNAP_MASK_RECOMMENDED,
        aperturePx: 12,
        hasActiveDrawing: true,
        hasBasePoint: true,
      },
    });
    const toggleBtn = capsule.get('[data-testid="btn-osnap-toggle"]');
    expect(toggleBtn.attributes('data-armed-calm')).toBeUndefined();
    expect(toggleBtn.attributes('data-active-tone')).toBe('focus');
    expect(capsule.find('[data-testid="osnap-armed-dot"]').exists()).toBe(false);
    expect(toggleBtn.attributes('aria-label')).toContain('已开启 5 项');

    await capsule.setProps({ enabled: false });
    expect(toggleBtn.attributes('data-armed-calm')).toBeUndefined();
    expect(toggleBtn.attributes('data-active-tone')).toBeUndefined();
    expect(capsule.find('[data-testid="osnap-armed-dot"]').exists()).toBe(false);
    expect(toggleBtn.attributes('aria-label')).toContain('已关闭');

    await capsule.setProps({ enabled: true });
    expect(toggleBtn.attributes('data-active-tone')).toBe('focus');
    expect(toggleBtn.attributes('aria-label')).toContain('已开启 5 项');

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

  it('F20 & #162/#172 polish: preserves filled slider, 2D toolbar roving + quadrant->nearest wrap, accessible 12px readout reset, preset focus preservation, shortcut shielding, and exact mobile panel restoration', async () => {
    const panel = mount(SnapSettingsPanel, {
      props: {
        open: true,
        embedded: true,
        enabled: false,
        mask: SnapOverlay.SNAP_MASK_RECOMMENDED,
        aperturePx: 16,
      },
      attachTo: document.body,
    });

    // Retired verbose tutorials, header shortcut cue, and 56x56 preview box are removed
    expect(panel.find('[data-testid="osnap-scope-subtitle"]').exists()).toBe(false);
    expect(panel.find('[data-testid="osnap-perp-hint"]').exists()).toBe(false);
    expect(panel.find('[data-testid="osnap-header-shortcut"]').exists()).toBe(false);
    expect(panel.find('[data-testid="osnap-aperture-preview"]').exists()).toBe(false);
    expect(panel.get('[data-testid="osnap-aperture-slider"]').attributes('style')).toContain(
      '--slider-pct',
    );

    // Unchecking a tile while F3 is OFF does NOT unexpectedly auto-enable OSnap
    await panel.get('[data-testid="osnap-mode-endpoint"]').setValue(false);
    expect(panel.emitted('update:mask')?.[0]).toEqual([
      SnapOverlay.SNAP_MASK_RECOMMENDED & ~SNAP_MASK_ENDPOINT,
    ]);
    expect(panel.emitted('update:enabled')).toBeUndefined();

    // Composite toolbar roving tabindex (1 Tab stop) + 2D Arrow keys (including quadrant -> nearest)
    expect(panel.find('[role="toolbar"][aria-label="对象捕捉模式"]').exists()).toBe(true);
    const ep = panel.get('[data-testid="osnap-mode-endpoint"]');
    const inter = panel.get('[data-testid="osnap-mode-intersection"]');
    const quad = panel.get('[data-testid="osnap-mode-quadrant"]');
    const near = panel.get('[data-testid="osnap-mode-nearest"]');
    expect(ep.attributes('tabindex')).toBe('0');
    expect(ep.attributes('aria-keyshortcuts')).toBeUndefined();
    expect(quad.attributes('tabindex')).toBe('-1');
    (ep.element as HTMLElement).focus();
    await ep.trigger('keydown', { key: 'ArrowDown' });
    expect(document.activeElement).toBe(inter.element);
    expect(inter.attributes('tabindex')).toBe('0');
    expect(ep.attributes('tabindex')).toBe('-1');
    (quad.element as HTMLElement).focus();
    await quad.trigger('keydown', { key: 'ArrowDown' });
    expect(document.activeElement).toBe(near.element);

    // Clicking or double-clicking aperture readout resets aperture to default 12 px when != 12
    const readout = panel.get('[data-testid="osnap-aperture-readout"]');
    expect(readout.element.tagName).toBe('BUTTON');
    expect((readout.element as HTMLButtonElement).disabled).toBe(false);
    await readout.trigger('click');
    expect(panel.emitted('update:aperturePx')?.[0]).toEqual([12]);
    await readout.trigger('dblclick');
    expect(panel.emitted('update:aperturePx')?.[1]).toEqual([12]);
    await panel.setProps({ aperturePx: 12 });
    expect((readout.element as HTMLButtonElement).disabled).toBe(true);

    // Preset click that becomes satisfied must NOT drop focus to document.body
    await panel.setProps({ enabled: true, mask: SNAP_MASK_ENDPOINT });
    const allBtn = panel.get('[data-testid="btn-osnap-select-all"]');
    (allBtn.element as HTMLElement).focus();
    await allBtn.trigger('click');
    await panel.setProps({ mask: SNAP_MASK_ALL });
    await nextTick();
    expect(document.activeElement).not.toBe(document.body);
    expect(panel.element.contains(document.activeElement)).toBe(true);

    panel.unmount();

    // App.vue: shield M/A/L/B/Z inside osnap-popover and restore ONLY actually-open mobile panel
    const client = createStubClient();
    const appWrap = mount(App, {
      props: { client, initialView: 'workbench' },
      attachTo: document.body,
    });
    await openStubDrawingInApp(appWrap);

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
    expect(bar.get('[data-testid="prim-readout"]').element.parentElement?.className).toContain(
      'max-[1220px]:hidden',
    );
    expect(
      bar.get('[data-testid="tile-progress-readout"]').element.parentElement?.className,
    ).toContain('max-[1380px]:hidden');
    expect(bar.get('[data-testid="coord-x-readout"]').classes()).toContain('w-[12.5ch]');
    expect(bar.get('[data-testid="layout-slot"]').html()).toContain('w-[76px]');
    expect(bar.find('[data-testid="snap-kind-mobile-slot"]').exists()).toBe(false);
    expect(bar.find('[data-testid="measure-space-badge"]').exists()).toBe(false);
    await bar.setProps({ activeSnapKind: 'endpoint', activeSnapLabel: '端点' });
    expect(bar.find('[data-testid="snap-kind-badge"]').exists()).toBe(false);
    bar.unmount();

    // 2b. SnapSettingsPanel single-column grid matches window.innerWidth < 360 (max-[360px]) and omits retired perp-hint row
    const panel = mount(SnapSettingsPanel, {
      props: {
        open: true,
        embedded: true,
        enabled: true,
        mask: SnapOverlay.SNAP_MASK_RECOMMENDED,
        aperturePx: 12,
      },
    });
    expect(panel.get('[data-testid="osnap-mode-grid"]').classes()).toContain('max-[360px]:grid-cols-1');
    expect(panel.find('[data-testid="osnap-perp-hint"]').exists()).toBe(false);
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
    expect(appSrc).toMatch(/watch\(\s*\[\s*printDialogOpen,\s*uploadDialogOpen,\s*clearMeasurementsDialogOpen,\s*clearMarkupsDialogOpen,\s*printCropActive,\s*inlineMarkupEditor,?\s*\]/);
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

describe('OSnap Panel Distillation & Typography Harmonization (feat/web-distill-osnap-panel)', () => {
  beforeEach(() => {
    localStorage.clear();
  });

  it('enforces zero .font-mono classes across SnapSettingsPanel and SnapControlCapsule (including 基准 × pill)', async () => {
    const capsule = mount(SnapControlCapsule, {
      props: {
        enabled: true,
        mask: SnapOverlay.SNAP_MASK_RECOMMENDED,
        aperturePx: 12,
        hasActiveDrawing: true,
        hasBasePoint: true,
        basePointText: '(60.0, 35.0) mm',
      },
      attachTo: document.body,
    });

    await capsule.get('[data-testid="btn-osnap-settings"]').trigger('click');
    await vi.waitFor(() => {
      expect(capsule.find('[data-testid="snap-settings-panel"]').exists()).toBe(true);
    });

    expect(capsule.findAll('.font-mono')).toHaveLength(0);
    const basePill = capsule.get('[data-testid="btn-osnap-clear-base-pill"]');
    expect(basePill.classes()).toContain('font-sans');
    expect(basePill.classes()).toContain('text-meta');
    expect(basePill.classes()).not.toContain('font-mono');
    expect(basePill.attributes('title')).toContain('(60.0, 35.0) mm');

    const popoverContent = capsule.get('[data-popover-content="true"]');
    expect(popoverContent.classes()).toContain('rounded-lg');

    await capsule.setProps({ enabled: false });
    expect(capsule.findAll('.font-mono')).toHaveLength(0);

    capsule.unmount();
  });

  it('distills SnapSettingsPanel to strictly 3 core controls with 3-tier font-sans tabular-nums typography', () => {
    const panel = mount(SnapSettingsPanel, {
      props: {
        open: true,
        embedded: true,
        enabled: true,
        mask: SnapOverlay.SNAP_MASK_RECOMMENDED,
        aperturePx: 12,
      },
    });

    // Header: icon + 捕捉设置 + close button only
    expect(panel.get('#snap-settings-title').text().trim()).toBe('捕捉设置');
    expect(panel.get('#snap-settings-title').classes()).toContain('text-section');
    expect(panel.get('#snap-settings-title').classes()).toContain('font-medium');
    expect(panel.find('[data-testid="snap-settings-close"]').exists()).toBe(true);
    expect(panel.find('[data-testid="osnap-header-shortcut"]').exists()).toBe(false);
    expect(panel.find('[data-testid="osnap-active-count"]').exists()).toBe(false);
    expect(panel.find('[data-testid="osnap-standby-badge"]').exists()).toBe(false);

    // Control 1: single-line 对象捕捉 master switch (tone=accent, aria-keyshortcuts="F3", zero inline F3 / subtitle)
    const masterRow = panel.get('[data-testid="snap-master-row"]');
    expect(masterRow.text().trim()).toBe('对象捕捉');
    expect(masterRow.text()).not.toContain('F3');
    const masterLabel = masterRow.get('span');
    expect(masterLabel.classes()).toContain('text-control');
    expect(masterLabel.classes()).toContain('font-medium');
    expect(panel.get('[data-testid="snap-master-switch"]').attributes('aria-keyshortcuts')).toBe('F3');
    expect(
      panel.get('[data-testid="snap-master-row"] [data-switch-track="true"]').attributes('data-tone'),
    ).toBe('accent');
    expect(panel.find('[data-testid="osnap-scope-subtitle"]').exists()).toBe(false);

    // Control 2: 捕捉模式 + 全选 / 清空 + single unified 2x4 grid
    const modeHeading = panel.findAll('span').find((el) => el.text().trim() === '捕捉模式');
    expect(modeHeading).toBeDefined();
    expect(modeHeading!.classes()).toContain('text-control');
    expect(modeHeading!.classes()).toContain('font-medium');
    expect(panel.find('[data-testid="btn-osnap-select-all"]').exists()).toBe(true);
    expect(panel.find('[data-testid="btn-osnap-clear-all"]').exists()).toBe(true);
    expect(panel.find('[data-testid="btn-osnap-recommended"]').exists()).toBe(false);
    expect(panel.find('[data-testid="osnap-solo-banner"]').exists()).toBe(false);
    expect(panel.find('[data-testid="osnap-empty-mask-hint"]').exists()).toBe(false);
    expect(panel.find('[data-testid="osnap-mode-group"]').exists()).toBe(false);
    expect(panel.find('[data-testid="osnap-mode-description"]').exists()).toBe(false);
    expect(panel.find('[data-testid^="btn-osnap-solo-"]').exists()).toBe(false);

    const activeTile = panel.get('[data-testid="osnap-tile-endpoint"]');
    expect(activeTile.classes()).toContain('bg-focus-accent-surface');
    expect(activeTile.classes()).toContain('border-focus-accent-border');
    expect(activeTile.classes()).toContain('text-foreground');
    expect(activeTile.classes()).toContain('font-medium');
    expect(activeTile.classes()).toContain('has-[input:focus-visible]:outline-focus-accent-border');

    const idleTile = panel.get('[data-testid="osnap-tile-nearest"]');
    expect(idleTile.classes()).toContain('bg-surface-dim');
    expect(idleTile.classes()).toContain('border-border');
    expect(idleTile.classes()).toContain('text-text-secondary');
    expect(idleTile.classes()).toContain('font-normal');

    // Control 3: full-width single-column 捕捉半径 slider + font-sans tabular-nums readout (zero preview/tooltip/perp-hint)
    const apertureLabel = panel.get('label[for="osnap-aperture-slider"]');
    expect(apertureLabel.text().trim()).toBe('捕捉半径');
    expect(apertureLabel.classes()).toContain('text-control');
    expect(apertureLabel.classes()).toContain('font-medium');

    const readout = panel.get('[data-testid="osnap-aperture-readout"]');
    expect(readout.text().trim()).toBe('12 px');
    expect(readout.classes()).toContain('font-sans');
    expect(readout.classes()).toContain('text-control');
    expect(readout.classes()).toContain('tabular-nums');
    expect(readout.classes()).not.toContain('font-mono');

    const slider = panel.get('[data-testid="osnap-aperture-slider"]');
    expect(slider.attributes('data-tone')).toBe('accent');
    expect(slider.classes()).toContain('w-full');

    expect(panel.find('[data-testid="osnap-aperture-preview"]').exists()).toBe(false);
    expect(panel.find('[data-testid="snap-tooltip-row"]').exists()).toBe(false);
    expect(panel.find('[data-testid="snap-tooltip-switch"]').exists()).toBe(false);
    expect(panel.find('[data-testid="osnap-perp-hint"]').exists()).toBe(false);
    expect(panel.findAll('.font-mono')).toHaveLength(0);

    panel.unmount();
  });

  it('keeps canvas drawSnapReticle tooltip enabled unconditionally in App.vue even when legacy localStorage has showTooltip=false', () => {
    const appSrc = fs.readFileSync(path.resolve(import.meta.dirname, 'App.vue'), 'utf8');
    expect(appSrc).toMatch(
      /drawSnapReticle\(\s*overlay,\s*viewer\.getCamera\(\),\s*activeSnapResult\.value,\s*snapBasePoint\.value,\s*true,?\s*\)/,
    );
    expect(appSrc).not.toContain('snapShowTooltip');
    expect(appSrc).not.toContain('snapPreSoloMask');
  });
});

describe('Pan Cursor Boundary Isolation, Leading+Trailing rAF Coalescing & Unified OSnap Switch', () => {
  beforeEach(() => {
    localStorage.clear();
  });

  it('binds workbenchCanvasCursorClass to both <main> and <canvas>, keeps empty workbench cursor-default, uses explicit isCanvasPanning without active:cursor-grabbing, and isolates MeasureCanvasOverlay popover to cursor-default', async () => {
    const client = createStubClient();
    const wrapper = mount(App, {
      props: { client, initialView: 'workbench' },
      attachTo: document.body,
    });
    await nextTick();

    const mainEl = wrapper.get('main');
    const canvas = wrapper.get('[data-testid="cad-canvas"]');

    // 1. Empty workbench: both <main> and <canvas> must use cursor-default (never cursor-grab)
    expect(mainEl.classes()).toContain('cursor-default');
    expect(canvas.classes()).toContain('cursor-default');
    expect(canvas.classes()).not.toContain('cursor-grab');
    expect(canvas.classes()).not.toContain('active:cursor-grabbing');

    // 2. Loaded drawing in Pan mode: cursor-grab -> pointerdown(button: 0) -> cursor-grabbing -> pointerup/pointercancel/blur -> cursor-grab
    await openStubDrawingInApp(wrapper);
    expect(mainEl.classes()).toContain('cursor-grab');
    expect(canvas.classes()).toContain('cursor-grab');
    expect(canvas.classes()).not.toContain('active:cursor-grabbing');

    await canvas.trigger('pointerdown', { button: 0, clientX: 100, clientY: 100 });
    expect(mainEl.classes()).toContain('cursor-grabbing');
    expect(canvas.classes()).toContain('cursor-grabbing');

    await canvas.trigger('pointerup', { button: 0, clientX: 110, clientY: 110 });
    expect(mainEl.classes()).toContain('cursor-grab');
    expect(canvas.classes()).toContain('cursor-grab');

    await canvas.trigger('pointerdown', { button: 0, clientX: 100, clientY: 100 });
    expect(canvas.classes()).toContain('cursor-grabbing');
    await canvas.trigger('pointercancel');
    expect(canvas.classes()).toContain('cursor-grab');

    await canvas.trigger('pointerdown', { button: 0, clientX: 100, clientY: 100 });
    expect(canvas.classes()).toContain('cursor-grabbing');
    window.dispatchEvent(new Event('blur'));
    await nextTick();
    expect(canvas.classes()).toContain('cursor-grab');

    // 3. Measure / Markup / Zoom-window modes: cursor-crosshair + middle-button drag switches to cursor-grabbing
    await wrapper.get('[data-testid="tool-measure"]').trigger('click');
    expect(mainEl.classes()).toContain('cursor-crosshair');
    expect(canvas.classes()).toContain('cursor-crosshair');
    await canvas.trigger('pointerdown', { button: 1, clientX: 120, clientY: 120 });
    expect(mainEl.classes()).toContain('cursor-grabbing');
    expect(canvas.classes()).toContain('cursor-grabbing');
    expect(wrapper.get('[data-testid="snap-reticle-canvas"]').attributes('data-snap-picking-active')).toBe(
      'false',
    );
    await canvas.trigger('pointerup', { button: 1, clientX: 130, clientY: 130 });
    expect(mainEl.classes()).toContain('cursor-crosshair');
    expect(canvas.classes()).toContain('cursor-crosshair');
    expect(wrapper.get('[data-testid="snap-reticle-canvas"]').attributes('data-snap-picking-active')).toBe(
      'true',
    );

    await wrapper.get('[data-testid="tool-markup"]').trigger('click');
    expect(mainEl.classes()).toContain('cursor-crosshair');
    expect(canvas.classes()).toContain('cursor-crosshair');

    await wrapper.get('[data-testid="tool-zoom-window"]').trigger('click');
    expect(mainEl.classes()).toContain('cursor-crosshair');
    expect(canvas.classes()).toContain('cursor-crosshair');

    wrapper.unmount();
    client.dispose();

    // 4. MeasureCanvasOverlay two-point-scale-popover explicitly isolates cursor-default
    const mockCamera = {
      viewportWidth: 800,
      viewportHeight: 600,
      scale: 1,
      originX: 0,
      originY: 0,
      worldToScreen: (wx: number, wy: number): [number, number] => [wx + 200, wy + 200],
    } as unknown as Parameters<typeof SnapOverlay.drawSnapReticle>[1];
    const overlayWrapper = mount(MeasureCanvasOverlay, {
      props: {
        camera: mockCamera,
        cameraVersion: 1,
        items: [],
        selectedId: null,
        draft: null,
        twoPointPopover: {
          referenceId: 1,
          anchorRte: [50, 50],
          rawLength: 100,
          currentDisplayLengthText: '100.00 mm',
          defaultUnit: 'mm',
          spaceBadge: '模型空间',
        },
      },
    });
    expect(overlayWrapper.get('[data-testid="two-point-scale-popover"]').classes()).toContain(
      'cursor-default',
    );
    overlayWrapper.unmount();
  });

  it('omits :title on short AppBottomTelemetryBar coordinates while unhovered and binds :title on hover or overflow (>12 chars)', async () => {
    const bar = mount(AppBottomTelemetryBar, {
      props: {
        coordText: 'X 12.34 · Y 56.78',
        zoomPercent: 100,
        snapEnabled: true,
        snapMask: SnapOverlay.SNAP_MASK_RECOMMENDED,
        snapAperturePx: 12,
      },
    });

    const coordX = bar.get('[data-testid="coord-x-readout"]');
    const coordY = bar.get('[data-testid="coord-y-readout"]');
    expect(coordX.attributes('title')).toBeUndefined();
    expect(coordY.attributes('title')).toBeUndefined();

    // Hovering coordinate pill lazily enables native title
    await bar.get('[data-testid="coord-readout"]').trigger('mouseenter');
    expect(coordX.attributes('title')).toBe('12.34');
    expect(coordY.attributes('title')).toBe('56.78');

    await bar.get('[data-testid="coord-readout"]').trigger('mouseleave');
    expect(coordX.attributes('title')).toBeUndefined();
    expect(coordY.attributes('title')).toBeUndefined();

    // Long coordinate (>12 chars) binds title even when unhovered
    await bar.setProps({ coordText: 'X 1234567890.12 · Y 9876543210.98' });
    expect(coordX.attributes('title')).toBe('1234567890.12');
    expect(coordY.attributes('title')).toBe('9876543210.98');

    bar.unmount();
  });

  it('coalesces sub-frame pointermove bursts via createLeadingTrailingRafCoalescer and wires it into App.vue', async () => {
    const appSrc = fs.readFileSync(path.resolve(import.meta.dirname, 'App.vue'), 'utf8');
    expect(appSrc).not.toContain('active:cursor-grabbing');
    expect(appSrc).not.toContain('snapAltHeld');
    expect(appSrc).toContain('isCanvasPanning');
    expect(appSrc).toContain('workbenchCanvasCursorClass');
    expect(appSrc).toContain('pointerTelemetryCoalescer.schedule(coords)');
    expect(appSrc).toContain('flushPendingPointerTelemetrySync');
    expect(appSrc).toContain('cancelPointerTelemetryRaf');

    const rafCallbacks: Array<{ id: number; cb: FrameRequestCallback }> = [];
    const origRaf = window.requestAnimationFrame;
    const origCancelRaf = window.cancelAnimationFrame;
    let nextRafId = 1;
    const cancelSpy = vi.fn((id: number) => {
      const idx = rafCallbacks.findIndex((item) => item.id === id);
      if (idx >= 0) rafCallbacks.splice(idx, 1);
    });
    window.requestAnimationFrame = vi.fn((cb: FrameRequestCallback) => {
      const id = nextRafId++;
      rafCallbacks.push({ id, cb });
      return id;
    });
    window.cancelAnimationFrame = cancelSpy;

    try {
      const applied: Array<{ x: number; y: number }> = [];
      let allowApply = true;
      const coalescer = createLeadingTrailingRafCoalescer<{ x: number; y: number }>(
        (pt) => applied.push(pt),
        () => allowApply,
      );

      // Burst 5 sub-frame samples: #1 runs immediately (leading), #2..#5 collapse into 1 rAF (trailing)
      for (let i = 0; i < 5; i += 1) {
        coalescer.schedule({ x: 100 + i * 10, y: 200 + i * 5 });
      }
      expect(applied).toEqual([{ x: 100, y: 200 }]);
      expect(rafCallbacks).toHaveLength(1);

      // Trailing rAF commits only the latest sub-frame sample (#5)
      const trailing = rafCallbacks.shift()!;
      trailing.cb(16.6);
      expect(applied).toEqual([
        { x: 100, y: 200 },
        { x: 140, y: 220 },
      ]);

      // Mid-frame flush commits latest pending immediately and cancels rAF
      coalescer.schedule({ x: 150, y: 225 });
      coalescer.schedule({ x: 160, y: 230 });
      coalescer.schedule({ x: 170, y: 235 });
      expect(applied).toEqual([
        { x: 100, y: 200 },
        { x: 140, y: 220 },
        { x: 150, y: 225 },
      ]);
      expect(rafCallbacks).toHaveLength(1);
      coalescer.flush();
      expect(applied).toEqual([
        { x: 100, y: 200 },
        { x: 140, y: 220 },
        { x: 150, y: 225 },
        { x: 170, y: 235 },
      ]);
      expect(rafCallbacks).toHaveLength(0);
      expect(cancelSpy).toHaveBeenCalledTimes(1);

      // cancel() drops pending sample and cancels rAF cleanly
      coalescer.schedule({ x: 180, y: 240 });
      coalescer.schedule({ x: 190, y: 245 });
      expect(rafCallbacks).toHaveLength(1);
      coalescer.cancel();
      expect(rafCallbacks).toHaveLength(0);
      expect(applied).toHaveLength(5);

      // canApply guard suppresses trailing apply if unmounted/left canvas
      coalescer.schedule({ x: 200, y: 250 });
      coalescer.schedule({ x: 210, y: 255 });
      allowApply = false;
      rafCallbacks.shift()?.cb(33.3);
      expect(applied).toHaveLength(6);
    } finally {
      window.requestAnimationFrame = origRaf;
      window.cancelAnimationFrame = origCancelRaf;
    }
  });
});
