import fs from 'node:fs';
import path from 'node:path';
import { flushPromises, mount } from '@vue/test-utils';
import { XCadClient } from '@xcad/sdk';
import { describe, expect, it, vi } from 'vitest';
import { defineComponent, h, ref } from 'vue';
import App from './App.vue';
import AppTopbar from './components/AppTopbar.vue';
import DisplaySettingsPanel from './components/DisplaySettingsPanel.vue';
import MinimapOverlay from './components/MinimapOverlay.vue';
import { Switch } from './components/ui/switch';
import { ToggleGroup, ToggleGroupItem } from './components/ui/toggle-group';
import { handleStubDrawingFetch } from './test-workbench-stub';

describe('DisplaySettingsPanel distillation & F3-F15 closure', () => {
  it('uses standard 300px FloatingPanel width, amber icon, px-3 padding, 12px labels, zero sliders/subtitles/duplicate readout, and full-row label hit targets (F3-F8, F11, F13, F15)', async () => {
    const wrapper = mount(DisplaySettingsPanel, {
      props: {
        open: true,
        mode: 'full',
        themePreference: 'dark',
        resolvedTheme: 'dark',
        showLineweight: true,
        showText: true,
        showMinimap: true,
        showUcsIcon: true,
        viewRotationDeg: 0,
        watermarkEnabled: false,
        watermarkEnforced: false,
      },
    });

    const panel = wrapper.get('[data-testid="display-settings-panel"]');
    const panelClass = panel.attributes('class') ?? '';
    expect(panelClass).toContain('z-[35]');
    expect(panelClass).not.toContain('336px');
    // Keeps safe mobile minimap clearance with a >=200px usable landscape floor when showMinimap is enabled
    expect(panelClass).toContain('max-[640px]:max-h-[min(calc(100vh-var(--xcad-topbar-offset,148px)-56px),max(200px,calc(100vh-var(--xcad-topbar-offset,148px)-164px)))]');

    // Header icon uses amber text-focus-accent (not text-text-secondary)
    const headerIcon = panel.find('svg');
    expect(headerIcon.attributes('class')).toContain('text-focus-accent');
    expect(headerIcon.attributes('class')).not.toContain('text-text-secondary');

    // Horizontal padding unified to px-3 (zero px-3.5)
    expect(wrapper.html()).not.toContain('px-3.5');

    // Zero sliders, zero static subtitles, zero duplicate rotation readout
    expect(wrapper.find('[data-testid="lineweight-scale-slider"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="lineweight-scale-readout"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="watermark-opacity-slider"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="watermark-opacity-readout"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="watermark-angle-slider"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="watermark-angle-readout"]').exists()).toBe(false);

    const text = wrapper.text();
    expect(text).not.toContain('0.01 mm');
    expect(text).not.toContain('SHX');
    expect(text).not.toContain('4:3');
    expect(text).not.toContain('三角板');
    expect(text).not.toContain('三端一致');
    expect(text).not.toContain('2D 视图旋转');
    expect(text).toContain('视图旋转');
    expect(wrapper.findAll('span').filter((s) => s.text().trim() === '0°')).toHaveLength(0);

    // All 5 switches wrapped in full-row <label> with min-h-8 and cursor-pointer
    const labels = wrapper.findAll('label');
    expect(labels).toHaveLength(5);
    for (const lbl of labels) {
      expect(lbl.classes()).toContain('min-h-8');
      expect(lbl.classes()).toContain('cursor-pointer');
      expect(lbl.classes()).toContain('select-none');
      const titleSpan = lbl.find('span.text-control');
      expect(titleSpan.exists()).toBe(true);
      expect(titleSpan.classes()).toContain('font-sans');
      expect(titleSpan.classes()).toContain('font-medium');
      expect(titleSpan.classes()).toContain('text-foreground');
    }

    // Toggling watermark ON in non-enforced mode adds ZERO extra sliders or lock badges
    const beforeHtmlLen = wrapper.find('[data-testid="watermark-settings-section"]').findAll('*').length;
    await wrapper.setProps({ watermarkEnabled: true });
    expect(wrapper.find('[data-testid="watermark-opacity-slider"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="watermark-angle-slider"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="watermark-enforced-badge"]').exists()).toBe(false);
    const afterHtmlLen = wrapper.find('[data-testid="watermark-settings-section"]').findAll('*').length;
    expect(afterHtmlLen).toBe(beforeHtmlLen);

    // Enforced mode renders compact RiLockLine lock badge and cursor-not-allowed row
    await wrapper.setProps({ watermarkEnforced: true });
    expect(wrapper.find('[data-testid="watermark-enforced-badge"]').exists()).toBe(true);
    const wmLabel = wrapper.get('label[for="toggle-watermark"]');
    expect(wmLabel.classes()).toContain('cursor-not-allowed');

    wrapper.unmount();

    // Dead DisplaySettingsDialog.vue has been removed (F13)
    const legacyDialogPath = path.resolve(import.meta.dirname, 'components', 'DisplaySettingsDialog.vue');
    expect(fs.existsSync(legacyDialogPath)).toBe(false);
  });

  it('upgrades ToggleGroup to role="radiogroup" with roving tabindex and Arrow/Home/End keyboard selection (F9)', async () => {
    const selected = ref('dark');
    const Host = defineComponent({
      setup() {
        return () =>
          h(
            ToggleGroup,
            {
              modelValue: selected.value,
              label: '外观主题',
              'onUpdate:modelValue': (v: string) => {
                selected.value = v;
              },
            },
            () => [
              h(ToggleGroupItem, { value: 'dark', 'data-testid': 'opt-dark' }, () => '深色'),
              h(ToggleGroupItem, { value: 'light', 'data-testid': 'opt-light' }, () => '浅色'),
              h(ToggleGroupItem, { value: 'gray', 'data-testid': 'opt-gray' }, () => '护眼灰'),
            ],
          );
      },
    });

    const wrapper = mount(Host, { attachTo: document.body });
    try {
      const group = wrapper.get('[role="radiogroup"]');
      expect(group.attributes('aria-label')).toBe('外观主题');

      const optDark = wrapper.get('[data-testid="opt-dark"]');
      const optLight = wrapper.get('[data-testid="opt-light"]');
      const optGray = wrapper.get('[data-testid="opt-gray"]');

      expect(optDark.attributes('role')).toBe('radio');
      expect(optDark.attributes('aria-checked')).toBe('true');
      expect(optDark.attributes('aria-pressed')).toBeUndefined();
      expect(optDark.attributes('tabindex')).toBe('0');
      expect(optLight.attributes('aria-checked')).toBe('false');
      expect(optLight.attributes('tabindex')).toBe('-1');
      expect(optGray.attributes('tabindex')).toBe('-1');

      (optDark.element as HTMLButtonElement).focus();
      await optDark.trigger('keydown', { key: 'ArrowRight' });
      expect(selected.value).toBe('light');
      expect(document.activeElement).toBe(optLight.element);
      expect(optLight.attributes('tabindex')).toBe('0');
      expect(optDark.attributes('tabindex')).toBe('-1');

      await optLight.trigger('keydown', { key: 'End' });
      expect(selected.value).toBe('gray');
      expect(document.activeElement).toBe(optGray.element);

      await optGray.trigger('keydown', { key: 'ArrowRight' });
      expect(selected.value).toBe('dark');
      expect(document.activeElement).toBe(optDark.element);

      await optDark.trigger('keydown', { key: 'ArrowLeft' });
      expect(selected.value).toBe('gray');
      expect(document.activeElement).toBe(optGray.element);

      await optGray.trigger('keydown', { key: 'Home' });
      expect(selected.value).toBe('dark');
      expect(document.activeElement).toBe(optDark.element);
    } finally {
      wrapper.unmount();
    }
  });

  it('uses amber peer-focus-visible:outline-focus-accent-border on Switch track (F10)', () => {
    const wrapper = mount(Switch, {
      props: { modelValue: true },
    });
    const track = wrapper.get('[data-switch-track="true"]');
    const cls = track.attributes('class') ?? '';
    expect(cls).toContain('peer-focus-visible:outline-focus-accent-border');
    expect(cls).not.toContain('peer-focus-visible:outline-accent');
    wrapper.unmount();
  });

  it('renders subtle amber override micro-dot on AppTopbar settings button only when workbench has active override (F14)', async () => {
    const wrapper = mount(AppTopbar, {
      props: {
        activeView: 'workbench',
        activeDrawingTitle: 'plan.dxf',
        activeDrawingRevNo: 1,
        showWorkbenchTools: true,
        hasDisplayOverride: false,
        authMode: 'open',
        userName: '演示用户 1',
        peerCount: 0,
        connectionState: 'disconnected',
      },
    });

    expect(wrapper.find('[data-testid="display-settings-override-dot"]').exists()).toBe(false);
    expect(wrapper.get('[data-testid="btn-display-settings"]').attributes('aria-label')).toBe('设置');

    await wrapper.setProps({ hasDisplayOverride: true });
    const dot = wrapper.get('[data-testid="display-settings-override-dot"]');
    expect(dot.classes()).toContain('bg-focus-accent');
    expect(dot.classes()).toContain('w-1.5');
    expect(dot.classes()).toContain('h-1.5');
    expect(wrapper.get('[data-testid="btn-display-settings"]').attributes('aria-label')).toContain('非默认');

    // Hidden in library view and when workbench tools are hidden (no active drawing)
    await wrapper.setProps({ showWorkbenchTools: false });
    expect(wrapper.find('[data-testid="display-settings-override-dot"]').exists()).toBe(false);

    await wrapper.setProps({ showWorkbenchTools: true, activeView: 'library' });
    expect(wrapper.find('[data-testid="display-settings-override-dot"]').exists()).toBe(false);

    wrapper.unmount();
  });

  it('maps MinimapOverlay drag axes accurately under 90/180/270 deg viewRotationDeg (F12)', async () => {
    const wrapper = mount(MinimapOverlay, {
      props: {
        visible: true,
        thumbnailUrl: 'data:image/png;base64,AA==',
        sceneExtents: [0, 0, 200, 150],
        cameraViewBounds: [50, 40, 150, 110],
        theme: 'dark',
        viewRotationDeg: 90,
      },
    });

    const canvas = wrapper.get('[data-testid="minimap-canvas"]');
    const el = canvas.element as HTMLCanvasElement;
    el.getBoundingClientRect = () =>
      ({
        left: 100,
        top: 100,
        right: 292,
        bottom: 244,
        width: 192,
        height: 144,
        x: 100,
        y: 100,
        toJSON: () => ({}),
      }) as DOMRect;

    // Center (196, 172) -> world center (100, 75)
    await canvas.trigger('pointerdown', { clientX: 196, clientY: 172, pointerId: 1, button: 0 });
    const c0 = wrapper.emitted('navigate')?.[0] as [number, number];
    expect(c0[0]).toBeCloseTo(100, 0);
    expect(c0[1]).toBeCloseTo(75, 0);

    // At 90deg CCW rotation: screen +X corresponds to world -Y (X unchanged), screen -Y (up) corresponds to world +X!
    await canvas.trigger('pointermove', { clientX: 236, clientY: 172, pointerId: 1 });
    const rightPt = wrapper.emitted('navigate')?.[1] as [number, number];
    expect(rightPt[0]).toBeCloseTo(c0[0], 1);
    expect(rightPt[1]).toBeLessThan(c0[1] - 10);

    await canvas.trigger('pointermove', { clientX: 196, clientY: 132, pointerId: 1 });
    const upPt = wrapper.emitted('navigate')?.[2] as [number, number];
    expect(upPt[0]).toBeGreaterThan(c0[0] + 10);
    expect(upPt[1]).toBeCloseTo(c0[1], 1);

    await canvas.trigger('pointerup', { clientX: 196, clientY: 132, pointerId: 1 });

    // At 180deg rotation: screen +X -> world -X, screen -Y (up) -> world -Y
    await wrapper.setProps({ viewRotationDeg: 180 });
    await canvas.trigger('pointerdown', { clientX: 236, clientY: 132, pointerId: 2, button: 0 });
    const rot180Pt = wrapper.emitted('navigate')?.[3] as [number, number];
    expect(rot180Pt[0]).toBeLessThan(100 - 10);
    expect(rot180Pt[1]).toBeLessThan(75 - 10);
    await canvas.trigger('pointerup', { clientX: 236, clientY: 132, pointerId: 2 });

    wrapper.unmount();
  });

  it('persists showLineweight/showMinimap/showUcsIcon in localStorage, resets showText on reload, isolates viewRotationDeg per docId, and toggles topbar override dot (F12, F14)', async () => {
    window.localStorage.removeItem('xcad-display-settings-v1');

    const docs = [
      {
        docId: 'doc-rot-a',
        title: 'Sheet_A.dxf',
        revId: 'rev-a1',
        revNo: 1,
        layouts: [{ layoutId: 'lay-a', name: 'Model', isPaper: false, primCount: 10, xcfUrl: '/api/v1/drawings/doc-rot-a/layouts/lay-a/scene.xcf' }],
      },
      {
        docId: 'doc-rot-b',
        title: 'Sheet_B.dxf',
        revId: 'rev-b1',
        revNo: 1,
        layouts: [{ layoutId: 'lay-b', name: 'Model', isPaper: false, primCount: 10, xcfUrl: '/api/v1/drawings/doc-rot-b/layouts/lay-b/scene.xcf' }],
      },
    ];

    const makeClient = () =>
      new XCadClient({
        baseUrl: 'http://127.0.0.1:8091',
        fetchImpl: async (input, init) => {
          const url = String(input);
          if (url.endsWith('/api/v1/drawings') && (!init?.method || init.method === 'GET')) {
            return new Response(
              JSON.stringify(
                docs.map((d) => ({
                  docId: d.docId,
                  title: d.title,
                  revId: d.revId,
                  revNo: d.revNo,
                  layoutCount: 1,
                  annotationCount: 0,
                  updatedAt: '2026-12-24T00:00:00Z',
                })),
              ),
              { status: 200, headers: { 'Content-Type': 'application/json' } },
            );
          }
          for (const d of docs) {
            if (url.endsWith(`/api/v1/drawings/${d.docId}`)) {
              return new Response(JSON.stringify(d), {
                status: 200,
                headers: { 'Content-Type': 'application/json' },
              });
            }
            if (url.includes(`/api/v1/drawings/${d.docId}/layouts/`)) {
              return new Response(new ArrayBuffer(16), { status: 200 });
            }
          }
          const stub = handleStubDrawingFetch(input, init);
          if (stub) return stub;
          return new Response(JSON.stringify({ status: 'ok', engine: 'xcad', xcfVersion: 1 }), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          });
        },
      });

    const w1 = mount(App, {
      props: { client: makeClient(), initialView: 'library' },
      attachTo: document.body,
    });
    try {
      await flushPromises();
      // Open Sheet A from library
      await w1.get('[data-testid="library-open-doc-rot-a"]').trigger('click');
      await flushPromises();

      // Open DisplaySettingsPanel and toggle preferences + rotate Sheet A to 90deg
      await w1.get('[data-testid="btn-display-settings"]').trigger('click');
      await flushPromises();
      expect(w1.find('[data-testid="display-settings-override-dot"]').exists()).toBe(false);

      await w1.get('[data-testid="toggle-lineweight"]').setValue(false);
      await w1.get('[data-testid="toggle-show-text"]').setValue(false);
      await w1.get('[data-testid="toggle-show-minimap"]').setValue(false);
      await w1.get('[data-testid="toggle-show-ucs-icon"]').setValue(false);
      await flushPromises();

      // Topbar override dot lights up when showText is OFF
      expect(w1.find('[data-testid="display-settings-override-dot"]').exists()).toBe(true);

      // Re-enable showText -> dot disappears; rotate 90deg -> dot reappears
      await w1.get('[data-testid="toggle-show-text"]').setValue(true);
      await flushPromises();
      expect(w1.find('[data-testid="display-settings-override-dot"]').exists()).toBe(false);

      await w1.get('[data-testid="view-rotation-90"]').trigger('click');
      await flushPromises();
      expect(w1.find('[data-testid="display-settings-override-dot"]').exists()).toBe(true);
      expect(w1.get('[data-testid="view-rotation-90"]').attributes('aria-checked')).toBe('true');

      // Switch to library and open Sheet B -> rotation resets cleanly to 0deg (no leak from Sheet A!)
      await w1.get('[data-testid="nav-tab-library"]').trigger('click');
      await flushPromises();
      await w1.get('[data-testid="library-open-doc-rot-b"]').trigger('click');
      await flushPromises();
      expect(w1.find('[data-testid="display-settings-override-dot"]').exists()).toBe(false);
      await w1.get('[data-testid="btn-display-settings"]').trigger('click');
      await flushPromises();
      expect(w1.get('[data-testid="view-rotation-0"]').attributes('aria-checked')).toBe('true');

      // Verify localStorage saved showLineweight/showMinimap/showUcsIcon (NOT showText)
      const storedRaw = window.localStorage.getItem('xcad-display-settings-v1');
      expect(storedRaw).toBeTruthy();
      const stored = JSON.parse(storedRaw!) as Record<string, unknown>;
      expect(stored.showLineweight).toBe(false);
      expect(stored.showMinimap).toBe(false);
      expect(stored.showUcsIcon).toBe(false);
      expect(stored.showText).toBeUndefined();
    } finally {
      w1.unmount();
    }

    // Fresh App mount restores showLineweight/showMinimap/showUcsIcon=false while showText safely defaults to true!
    const w2 = mount(App, {
      props: { client: makeClient(), initialView: 'library' },
      attachTo: document.body,
    });
    try {
      await flushPromises();
      await w2.get('[data-testid="library-open-doc-rot-a"]').trigger('click');
      await flushPromises();
      await w2.get('[data-testid="btn-display-settings"]').trigger('click');
      await flushPromises();
      expect((w2.get('[data-testid="toggle-lineweight"]').element as HTMLInputElement).checked).toBe(false);
      expect((w2.get('[data-testid="toggle-show-minimap"]').element as HTMLInputElement).checked).toBe(false);
      expect((w2.get('[data-testid="toggle-show-ucs-icon"]').element as HTMLInputElement).checked).toBe(false);
      expect((w2.get('[data-testid="toggle-show-text"]').element as HTMLInputElement).checked).toBe(true);
    } finally {
      w2.unmount();
      window.localStorage.removeItem('xcad-display-settings-v1');
    }
  });
});
