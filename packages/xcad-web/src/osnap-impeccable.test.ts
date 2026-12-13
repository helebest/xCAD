import { SNAP_MASK_ALL, SNAP_MASK_ENDPOINT, XCadClient } from '@xcad/sdk';
import { mount } from '@vue/test-utils';
import { nextTick } from 'vue';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import App from './App.vue';
import AppBottomTelemetryBar from './components/AppBottomTelemetryBar.vue';
import AppLeftToolRail from './components/AppLeftToolRail.vue';
import SnapControlCapsule from './components/SnapControlCapsule.vue';
import * as SnapOverlay from './snap-overlay';

function createStubClient(): XCadClient {
  return new XCadClient({
    baseUrl: 'http://127.0.0.1:8090',
    fetchImpl: async (input) => {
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
    expect(popoverContent.classes()).toContain('rounded-lg');

    const embeddedPanel = popover.get('[data-testid="snap-settings-panel"]');
    expect(embeddedPanel.classes().join(' ')).toContain(
      'max-h-[min(600px,calc(100dvh-var(--xcad-topbar-offset,60px)-64px))]',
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

    // Opening popover in empty-canvas standby applies compact scrollable max-height to stay clear of onboarding card
    await wrapper.get('[data-testid="btn-osnap-settings"]').trigger('click');
    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="snap-settings-panel"]').exists()).toBe(true);
    });
    const standbyPanel = wrapper.get('[data-testid="snap-settings-panel"]');
    expect(standbyPanel.attributes('data-standby')).toBe('true');
    expect(standbyPanel.classes().join(' ')).toContain(
      'max-h-[min(360px,max(180px,calc(50dvh-180px)),calc(100dvh-var(--xcad-topbar-offset,60px)-64px))]',
    );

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
    expect(bar.get('[data-testid="snap-kind-badge"]').classes()).toContain('max-[480px]:hidden');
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
    const wrapper = mount(App, { props: { client }, attachTo: document.body });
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
    const wrapper = mount(App, { props: { client }, attachTo: document.body });

    // Empty canvas starts in quiet standby on SnapControlCapsule
    expect(wrapper.get('[data-testid="btn-osnap-toggle"]').attributes('data-standby')).toBe('true');
    expect(wrapper.find('[data-testid="tool-snap"]').exists()).toBe(false);

    // 1. Open MeasureModePanel -> open bottom OSnap popover -> MeasureModePanel MUST remain open!
    await wrapper.get('[data-testid="tool-measure"]').trigger('click');
    expect(wrapper.find('[data-testid="measure-mode-panel"]').exists()).toBe(true);

    const snapSettingsBtn = wrapper.get('[data-testid="btn-osnap-settings"]');
    await snapSettingsBtn.trigger('click');
    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="osnap-popover"]').exists()).toBe(true);
    });
    expect(wrapper.find('[data-testid="measure-mode-panel"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="snap-settings-panel"]').exists()).toBe(true);

    // 2. Escape closes ONLY osnap-popover, leaving MeasureModePanel open and returning focus to btn-osnap-settings
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="osnap-popover"]').exists()).toBe(false);
    });
    expect(wrapper.find('[data-testid="measure-mode-panel"]').exists()).toBe(true);
    await nextTick();
    expect(document.activeElement).toBe(snapSettingsBtn.element);

    // 3. Open MarkupModePanel -> open bottom OSnap popover -> MarkupModePanel MUST remain open!
    await wrapper.get('[data-testid="tool-markup"]').trigger('click');
    expect(wrapper.find('[data-testid="markup-mode-panel"]').exists()).toBe(true);
    await snapSettingsBtn.trigger('click');
    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="osnap-popover"]').exists()).toBe(true);
    });
    expect(wrapper.find('[data-testid="markup-mode-panel"]').exists()).toBe(true);

    // 4. Switching to 图纸库 closes osnap-popover cleanly
    await wrapper.get('[data-testid="nav-tab-library"]').trigger('click');
    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="osnap-popover"]').exists()).toBe(false);
    });

    wrapper.unmount();
    client.dispose();
  });
});
