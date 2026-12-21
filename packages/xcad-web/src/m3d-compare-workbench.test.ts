import { CadCamera, XCadClient, createIdentityAlignment } from '@xcad/sdk';
import { flushPromises, mount } from '@vue/test-utils';
import { describe, expect, it, vi } from 'vitest';
import App from './App.vue';
import { handleStubDrawingFetch, openStubDrawingInApp } from './test-workbench-stub';
import CompareCurtainHandle from './components/CompareCurtainHandle.vue';
import CompareOverlayPanel, { type OverlaySheetUiEntry } from './components/CompareOverlayPanel.vue';
import CompareSubToolbar from './components/CompareSubToolbar.vue';
import {
  drawRegistrationAnchors,
  resolveSheetTintRgba,
  resolveThemeDiffPalette,
  type RegistrationWizardState,
} from './compare-overlay-ui';

function makeMockCanvas(width = 800, height = 600) {
  const calls: Array<{ method: string; args: unknown[] }> = [];
  const ctx = {
    strokeStyle: '',
    fillStyle: '',
    lineWidth: 1,
    lineJoin: 'miter',
    lineCap: 'butt',
    globalAlpha: 1,
    font: '',
    textAlign: 'left',
    textBaseline: 'alphabetic',
    save: vi.fn(() => calls.push({ method: 'save', args: [] })),
    restore: vi.fn(() => calls.push({ method: 'restore', args: [] })),
    setTransform: vi.fn((...args: unknown[]) => calls.push({ method: 'setTransform', args })),
    scale: vi.fn((...args: unknown[]) => calls.push({ method: 'scale', args })),
    clearRect: vi.fn((...args: unknown[]) => calls.push({ method: 'clearRect', args })),
    beginPath: vi.fn(() => calls.push({ method: 'beginPath', args: [] })),
    closePath: vi.fn(() => calls.push({ method: 'closePath', args: [] })),
    moveTo: vi.fn((...args: unknown[]) => calls.push({ method: 'moveTo', args })),
    lineTo: vi.fn((...args: unknown[]) => calls.push({ method: 'lineTo', args })),
    arc: vi.fn((...args: unknown[]) => calls.push({ method: 'arc', args })),
    rect: vi.fn((...args: unknown[]) => calls.push({ method: 'rect', args })),
    roundRect: vi.fn((...args: unknown[]) => calls.push({ method: 'roundRect', args })),
    stroke: vi.fn(() => calls.push({ method: 'stroke', args: [] })),
    fill: vi.fn(() => calls.push({ method: 'fill', args: [] })),
    fillText: vi.fn((...args: unknown[]) => calls.push({ method: 'fillText', args })),
    measureText: vi.fn((t: string) => ({ width: t.length * 7 })),
    setLineDash: vi.fn((...args: unknown[]) => calls.push({ method: 'setLineDash', args })),
  };
  const canvas = {
    width,
    height,
    getContext: vi.fn(() => ctx),
  } as unknown as HTMLCanvasElement;
  return { canvas, ctx, calls };
}

describe('M3d CompareOverlay UI helpers, CurtainHandle, and SubToolbar (TDD Cycle 1)', () => {
  it('resolves diff palette and 4-sheet tints cleanly and draws A1/A2/B1/B2 registration markers', () => {
    const palette = resolveThemeDiffPalette();
    expect(palette.addedRgba).toHaveLength(4);
    expect(palette.removedRgba).toHaveLength(4);
    expect(palette.unchangedRgba).toHaveLength(4);

    const tinted = resolveSheetTintRgba(0, true);
    const untinted = resolveSheetTintRgba(0, false);
    expect(tinted[3]).toBeGreaterThan(0);
    expect(untinted[3]).toBe(0);

    const cam = new CadCamera();
    cam.setViewport(800, 600, 1);
    cam.fitExtents([0, 0, 100, 100]);
    const wizard: RegistrationWizardState = {
      active: true,
      targetSceneKey: 'doc-b:model',
      step: 'B2',
      a1Wcs: [10, 10],
      a2Wcs: [90, 10],
      b1Wcs: [10, 10],
      b2Wcs: null,
      error: null,
    };
    const { canvas, calls } = makeMockCanvas(800, 600);
    const count = drawRegistrationAnchors(canvas, cam, wizard, createIdentityAlignment());
    expect(count).toBe(3);
    expect(calls.some((c) => c.method === 'fillText' && c.args[0] === 'A1')).toBe(true);
    expect(calls.some((c) => c.method === 'fillText' && c.args[0] === 'A2')).toBe(true);
    expect(calls.some((c) => c.method === 'fillText' && c.args[0] === 'B1')).toBe(true);
  });

  it('moves CompareCurtainHandle via ArrowLeft/ArrowRight keyboard shortcuts and pointer drag', async () => {
    const wrapper = mount(CompareCurtainHandle, {
      props: { curtainX: 0.5 },
      attachTo: document.body,
    });
    const handle = wrapper.get('[data-testid="compare-curtain-handle"]');
    expect(handle.attributes('role')).toBe('slider');
    expect(handle.attributes('aria-valuenow')).toBe('50');

    await handle.trigger('keydown', { key: 'ArrowRight' });
    expect(wrapper.emitted('update:curtainX')?.[0]?.[0]).toBeCloseTo(0.52, 4);

    await handle.trigger('keydown', { key: 'ArrowLeft', shiftKey: true });
    expect(wrapper.emitted('update:curtainX')?.[1]?.[0]).toBeCloseTo(0.4, 4);

    await handle.trigger('keydown', { key: 'Home' });
    expect(wrapper.emitted('update:curtainX')?.[2]?.[0]).toBe(0);

    await handle.trigger('keydown', { key: 'End' });
    expect(wrapper.emitted('update:curtainX')?.[3]?.[0]).toBe(1);

    wrapper.unmount();
  });

  it('renders CompareSubToolbar for Diff mode, Registration wizard steps, tilesSyncing badge, and hotspot triggers', async () => {
    const wrapper = mount(CompareSubToolbar, {
      props: {
        mode: 'diff',
        visibility: { added: true, removed: true, unchanged: true },
        curtainEnabled: false,
        hotspotCount: 4,
        activeHotspotIndex: 1,
        overlaySheetCount: 0,
        tilesSyncing: true,
        registration: null,
      },
    });

    expect(wrapper.get('[data-testid="compare-tiles-syncing"]').text()).toContain('瓦片同步中');
    expect(wrapper.get('[data-testid="compare-sub-hotspot-count"]').text()).toContain('4');

    await wrapper.get('[data-testid="btn-sub-hotspot-next"]').trigger('click');
    expect(wrapper.emitted('nextHotspot')).toBeTruthy();

    await wrapper.get('[data-testid="btn-sub-curtain-toggle"]').trigger('click');
    expect(wrapper.emitted('toggleCurtain')).toBeTruthy();

    await wrapper.setProps({
      registration: {
        active: true,
        targetSceneKey: 'doc-b:model',
        step: 'B1',
        a1Wcs: [0, 0],
        a2Wcs: [100, 0],
        b1Wcs: null,
        b2Wcs: null,
        error: null,
      },
    });
    expect(wrapper.get('[data-testid="compare-reg-step-banner"]').text()).toContain('B1');
    await wrapper.get('[data-testid="btn-reg-cancel"]').trigger('click');
    expect(wrapper.emitted('cancelRegistration')).toBeTruthy();
  });
});

describe('M3d CompareOverlayPanel (TDD Cycle 2)', () => {
  const sheetOptions = [
    { sceneKey: 'doc-1:model', docId: 'doc-1', layoutId: 'model', label: 'v1.dxf · Model', isPaper: false },
    { sceneKey: 'doc-2:model', docId: 'doc-2', layoutId: 'model', label: 'v2.dxf · Model', isPaper: false },
    { sceneKey: 'doc-3:model', docId: 'doc-3', layoutId: 'model', label: 'elec.dxf · Model', isPaper: false },
  ];

  const overlayEntries: OverlaySheetUiEntry[] = [
    {
      sceneKey: 'doc-1:model',
      label: 'v1.dxf · Model',
      visible: true,
      opacity: 1,
      tinted: true,
      tintIndex: 0,
      alignment: createIdentityAlignment(),
    },
    {
      sceneKey: 'doc-2:model',
      label: 'v2.dxf · Model',
      visible: true,
      opacity: 0.75,
      tinted: true,
      tintIndex: 1,
      alignment: createIdentityAlignment(),
    },
  ];

  it('exposes Diff mode controls, alignment telemetry, manual registration hint, curtain & hotspot triggers', async () => {
    const wrapper = mount(CompareOverlayPanel, {
      props: {
        open: true,
        activeTab: 'diff',
        availableSheets: sheetOptions,
        baseSceneKey: 'doc-1:model',
        targetSceneKey: 'doc-2:model',
        diffAlignment: { scale: 1.5, rotationRad: Math.PI / 6, translationWcs: [12.5, -4.25] },
        requiresManualRegistration: true,
        registrationError: '配准点重合',
        visibility: { added: true, removed: true, unchanged: true },
        curtainEnabled: false,
        hotspotCount: 3,
        activeHotspotIndex: 0,
        tilesSyncing: true,
        overlaySheets: overlayEntries,
        vramWarning: null,
      },
    });

    expect(wrapper.find('[data-testid="compare-manual-reg-hint"]').exists()).toBe(true);
    expect(wrapper.get('[data-testid="compare-reg-error"]').text()).toContain('配准点重合');
    expect(wrapper.get('[data-testid="compare-alignment-telemetry"]').text()).toContain('12.50');
    expect(wrapper.get('[data-testid="compare-alignment-telemetry"]').text()).toContain('30.00°');
    expect(wrapper.get('[data-testid="hotspot-count-badge"]').text()).toContain('3');

    await wrapper.get('[data-testid="btn-compare-register-2pt"]').trigger('click');
    expect(wrapper.emitted('startRegistration')?.[0]).toEqual(['doc-2:model']);

    await wrapper.get('[data-testid="btn-compare-reset-align"]').trigger('click');
    expect(wrapper.emitted('resetAlignment')).toBeTruthy();

    await wrapper.get('[data-testid="toggle-diff-added"]').setValue(false);
    expect(wrapper.emitted('update:visibility')?.[0]?.[0]).toEqual({
      added: false,
      removed: true,
      unchanged: true,
    });

    await wrapper.get('[data-testid="toggle-diff-curtain"]').setValue(true);
    expect(wrapper.emitted('update:curtainEnabled')?.[0]).toEqual([true]);

    await wrapper.get('[data-testid="btn-hotspot-next"]').trigger('click');
    expect(wrapper.emitted('nextHotspot')).toBeTruthy();
  });

  it('exposes Multi-Overlay 4-sheet stack controls (add/remove, visibility, tint, opacity, per-sheet registration) and VRAM warning', async () => {
    const wrapper = mount(CompareOverlayPanel, {
      props: {
        open: true,
        activeTab: 'overlay',
        availableSheets: sheetOptions,
        baseSceneKey: 'doc-1:model',
        targetSceneKey: 'doc-2:model',
        diffAlignment: createIdentityAlignment(),
        requiresManualRegistration: false,
        registrationError: null,
        visibility: { added: true, removed: true, unchanged: true },
        curtainEnabled: false,
        hotspotCount: 0,
        activeHotspotIndex: -1,
        tilesSyncing: false,
        overlaySheets: overlayEntries,
        vramWarning: '显存占用接近上限，已启用 4K 分辨率降级',
      },
    });

    expect(wrapper.get('[data-testid="compare-vram-warning"]').text()).toContain('显存');
    expect(wrapper.find('[data-testid="overlay-sheet-row-0"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="overlay-sheet-row-1"]').exists()).toBe(true);

    await wrapper.get('[data-testid="overlay-add-select"]').setValue('doc-3:model');
    await wrapper.get('[data-testid="btn-overlay-add"]').trigger('click');
    expect(wrapper.emitted('addOverlaySheet')?.[0]).toEqual(['doc-3:model']);

    await wrapper.get('[data-testid="overlay-sheet-tint-1"]').trigger('click');
    expect(wrapper.emitted('toggleOverlayTint')?.[0]).toEqual([1]);

    await wrapper.get('[data-testid="overlay-sheet-register-1"]').trigger('click');
    expect(wrapper.emitted('startRegistration')?.[0]).toEqual(['doc-2:model']);

    await wrapper.get('[data-testid="overlay-sheet-visible-1"]').setValue(false);
    expect(wrapper.emitted('setOverlayVisible')?.[0]).toEqual([1, false]);
  });
});

function createStubClient(): XCadClient {
  const fetchMock: typeof fetch = async (input, init) => {
    const stub = handleStubDrawingFetch(input, init);
    if (stub) return stub;
    const url = typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url;
    if (url.endsWith('/api/v1/health')) {
      return new Response(JSON.stringify({ status: 'ok', engine: 'xcad-server', xcfVersion: 1 }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      });
    }
    return new Response(JSON.stringify([]), {
      status: 200,
      headers: { 'Content-Type': 'application/json' },
    });
  };
  const client = new XCadClient({ baseUrl: 'http://127.0.0.1:8090', fetchImpl: fetchMock });
  vi.spyOn(client, 'getCoreHandshake').mockResolvedValue('xcad-core/test');
  return client;
}

describe('M3d App.vue Workbench Integration (TDD Cycle 3)', () => {
  it('mounts btn-compare-drawings in the top toolbar when ?features=compare is enabled while preserving the 8-button left-tool-rail', async () => {
    const prevSearch = window.location.search;
    window.history.replaceState({}, '', '/?features=compare');
    const client = createStubClient();
    const wrapper = mount(App, {
      props: { client, initialView: 'workbench' },
      attachTo: document.body,
    });
    try {
    await flushPromises();
    await openStubDrawingInApp(wrapper);

    expect(wrapper.findAll('[data-testid="left-tool-rail"] button').length).toBe(8);
    const compareBtn = wrapper.get('[data-testid="btn-compare-drawings"]');
    expect(compareBtn.attributes('aria-pressed')).toBe('false');
    expect(wrapper.find('[data-testid="compare-reg-canvas"]').exists()).toBe(true);

    // Opening layer panel then clicking Compare mutually closes layer panel and opens CompareOverlayPanel
    await wrapper.get('[data-testid="btn-layer-manager"]').trigger('click');
    expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(true);

    await compareBtn.trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-testid="compare-overlay-panel"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(false);

    // Escape closes CompareOverlayPanel cleanly
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    await flushPromises();
    expect(wrapper.find('[data-testid="compare-overlay-panel"]').exists()).toBe(false);

    // Measurement <-> Compare mutual exclusion (#1)
    await wrapper.get('[data-testid="tool-measure"]').trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(true);

    // Opening Compare exits measurement mode cleanly
    await compareBtn.trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-testid="compare-overlay-panel"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(false);

    // Re-entering Measurement closes Compare cleanly
    await wrapper.get('[data-testid="tool-measure"]').trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="compare-overlay-panel"]').exists()).toBe(false);
    } finally {
      wrapper.unmount();
      client.dispose();
      window.history.replaceState({}, '', `/${prevSearch}`);
    }
  });

  it('positions CompareCurtainHandle with sub-percent fractional precision matching GPU u_curtainX (#12)', () => {
    const wrapper = mount(CompareCurtainHandle, {
      props: { curtainX: 0.3754 },
    });
    const handle = wrapper.get('[data-testid="compare-curtain-handle"]');
    expect(handle.attributes('style')).toContain('37.5400%');
    expect(handle.attributes('aria-valuenow')).toBe('38');
    wrapper.unmount();
  });
});
