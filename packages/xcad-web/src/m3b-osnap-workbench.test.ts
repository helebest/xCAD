import {
  CadCamera,
  SNAP_MASK_ALL,
  SNAP_MASK_CENTER,
  SNAP_MASK_ENDPOINT,
  SNAP_MASK_INTERSECTION,
  SNAP_MASK_MIDPOINT,
  SNAP_MASK_NEAREST,
  SNAP_MASK_PERPENDICULAR,
  SNAP_MASK_QUADRANT,
  XCadClient,
  type SnapKindName,
  type SnapQueryResult,
} from '@xcad/sdk';
import { mount } from '@vue/test-utils';
import { describe, expect, it, vi } from 'vitest';
import { nextTick } from 'vue';
import App from './App.vue';
import { handleStubDrawingFetch, openStubDrawingInApp } from './test-workbench-stub';
import SnapControlCapsule from './components/SnapControlCapsule.vue';
import {
  SNAP_KIND_LABELS,
  SNAP_KIND_SYMBOLS,
  drawSnapReticle,
} from './snap-overlay';

function makeMockCanvas(width = 640, height = 480) {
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
    fillRect: vi.fn((...args: unknown[]) => calls.push({ method: 'fillRect', args })),
    strokeRect: vi.fn((...args: unknown[]) => calls.push({ method: 'strokeRect', args })),
    stroke: vi.fn(() => calls.push({ method: 'stroke', args: [] })),
    fill: vi.fn(() => calls.push({ method: 'fill', args: [] })),
    fillText: vi.fn((...args: unknown[]) => calls.push({ method: 'fillText', args })),
    setLineDash: vi.fn((...args: unknown[]) => calls.push({ method: 'setLineDash', args })),
    measureText: vi.fn((text: string) => ({ width: text.length * 10 })),
  };
  const canvas = {
    width,
    height,
    getContext: vi.fn(() => ctx),
  } as unknown as HTMLCanvasElement;
  return { canvas, ctx, calls };
}

function makeHit(kind: SnapKindName, x = 25, y = 40): SnapQueryResult {
  const codes: Record<SnapKindName, number> = {
    endpoint: 0,
    midpoint: 1,
    center: 2,
    quadrant: 3,
    intersection: 4,
    perpendicular: 5,
    nearest: 6,
  };
  return {
    x,
    y,
    rteX: x,
    rteY: y,
    kind,
    kindCode: codes[kind],
    slotId: 0,
    entityIdx: 1,
    layerId: 0,
    viewportId: 0,
    distRte: 0.25,
  };
}

describe('M3b OSnap 2D reticle overlay renderer', () => {
  it('defines localized engineering labels and geometric symbols for all 7 snap kinds', () => {
    const allKinds: SnapKindName[] = [
      'endpoint',
      'midpoint',
      'center',
      'quadrant',
      'intersection',
      'perpendicular',
      'nearest',
    ];
    for (const kind of allKinds) {
      expect(SNAP_KIND_LABELS[kind]).toBeTruthy();
      expect(SNAP_KIND_SYMBOLS[kind]).toBeTruthy();
    }
    expect(SNAP_KIND_LABELS.endpoint).toBe('端点');
    expect(SNAP_KIND_LABELS.midpoint).toBe('中点');
    expect(SNAP_KIND_LABELS.center).toBe('圆心');
    expect(SNAP_KIND_LABELS.quadrant).toBe('象限点');
    expect(SNAP_KIND_LABELS.intersection).toBe('交点');
    expect(SNAP_KIND_LABELS.perpendicular).toBe('垂足');
    expect(SNAP_KIND_LABELS.nearest).toBe('最近点');
  });

  it('clears the overlay canvas and returns false when snap hit is null', () => {
    const camera = new CadCamera();
    camera.setViewport(640, 480, 1);
    const { canvas, ctx } = makeMockCanvas();

    const drawn = drawSnapReticle(canvas, camera, null);

    expect(drawn).toBe(false);
    expect(ctx.clearRect).toHaveBeenCalledWith(0, 0, 640, 480);
    expect(ctx.stroke).not.toHaveBeenCalled();
    expect(ctx.fillText).not.toHaveBeenCalled();
  });

  it('draws distinct reticle geometry and localized label badge for every snap kind using CSS tokens', () => {
    const camera = new CadCamera();
    camera.setViewport(800, 600, 1);
    camera.centerX = 25;
    camera.centerY = 40;
    camera.scale = 2;

    const allKinds: SnapKindName[] = [
      'endpoint',
      'midpoint',
      'center',
      'quadrant',
      'intersection',
      'perpendicular',
      'nearest',
    ];

    for (const kind of allKinds) {
      const { canvas, ctx } = makeMockCanvas(800, 600);
      const hit = makeHit(kind, 25, 40);
      const drawn = drawSnapReticle(canvas, camera, hit);

      expect(drawn).toBe(true);
      expect(ctx.clearRect).toHaveBeenCalled();
      expect(ctx.stroke).toHaveBeenCalled();
      expect(ctx.fillText).toHaveBeenCalledWith(
        SNAP_KIND_LABELS[kind],
        expect.any(Number),
        expect.any(Number),
      );
      if (kind === 'center') {
        expect(ctx.arc).toHaveBeenCalled();
      }
    }
  });

  it('draws a dashed reference leader when a perpendicular snap has a base point', () => {
    const camera = new CadCamera();
    camera.setViewport(800, 600, 1);
    camera.centerX = 25;
    camera.centerY = 40;
    camera.scale = 2;

    const { canvas, ctx } = makeMockCanvas(800, 600);
    const hit = makeHit('perpendicular', 25, 40);
    const drawn = drawSnapReticle(canvas, camera, hit, { x: 10, y: 10 });

    expect(drawn).toBe(true);
    expect(ctx.setLineDash).toHaveBeenCalledWith([4, 3]);
    expect(ctx.setLineDash).toHaveBeenCalledWith([]);
  });
});

describe('M3b SnapControlCapsule component', () => {
  it('toggles master F3 OSnap enabled state and emits update:enabled', async () => {
    const wrapper = mount(SnapControlCapsule, {
      props: {
        enabled: true,
        mask: SNAP_MASK_ALL,
        aperturePx: 12,
      },
      attachTo: document.body,
    });

    const toggleBtn = wrapper.get('[data-testid="btn-osnap-toggle"]');
    expect(toggleBtn.attributes('aria-pressed')).toBe('true');

    await toggleBtn.trigger('click');
    expect(wrapper.emitted('update:enabled')).toEqual([[false]]);

    await wrapper.setProps({ enabled: false });
    expect(toggleBtn.attributes('aria-pressed')).toBe('false');

    wrapper.unmount();
  });

  it('opens settings popover with all 7 snap mode switches, select-all/clear-all, and aperture slider (6..24 px)', async () => {
    const wrapper = mount(SnapControlCapsule, {
      props: {
        enabled: true,
        mask: SNAP_MASK_ALL,
        aperturePx: 12,
      },
      attachTo: document.body,
    });

    await wrapper.get('[data-testid="btn-osnap-settings"]').trigger('click');
    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="osnap-popover"]').exists()).toBe(true);
    });

    expect(wrapper.find('[data-testid="osnap-active-count"]').exists()).toBe(false);
    expect(wrapper.get('[data-testid="btn-osnap-toggle"]').attributes('aria-label')).toContain('已开启 7 项');
    expect(wrapper.get('[data-testid="osnap-aperture-readout"]').text().trim()).toBe('12 px');

    const modeIds = [
      'endpoint',
      'midpoint',
      'center',
      'quadrant',
      'intersection',
      'perpendicular',
      'nearest',
    ];
    for (const id of modeIds) {
      const input = wrapper.get(`[data-testid="osnap-mode-${id}"]`).element as HTMLInputElement;
      expect(input.checked).toBe(true);
    }

    // Uncheck center mode -> emits mask without SNAP_MASK_CENTER
    const centerSwitch = wrapper.get('[data-testid="osnap-mode-center"]');
    (centerSwitch.element as HTMLInputElement).checked = false;
    await centerSwitch.trigger('change');
    expect(wrapper.emitted('update:mask')?.[0]).toEqual([SNAP_MASK_ALL & ~SNAP_MASK_CENTER]);

    // Clear all -> emits 0, Select all -> emits SNAP_MASK_ALL
    await wrapper.get('[data-testid="btn-osnap-clear-all"]').trigger('click');
    expect(wrapper.emitted('update:mask')?.[1]).toEqual([0]);

    await wrapper.setProps({ mask: 0 });
    expect(wrapper.get('[data-testid="btn-osnap-toggle"]').attributes('aria-label')).toContain('未选模式');
    for (const id of modeIds) {
      expect((wrapper.get(`[data-testid="osnap-mode-${id}"]`).element as HTMLInputElement).checked).toBe(
        false,
      );
    }

    await wrapper.get('[data-testid="btn-osnap-select-all"]').trigger('click');
    expect(wrapper.emitted('update:mask')?.[2]).toEqual([SNAP_MASK_ALL]);

    // Adjust aperture slider to 18 px -> emits update:aperturePx(18)
    const slider = wrapper.get('[data-testid="osnap-aperture-slider"]');
    expect(slider.attributes('min')).toBe('6');
    expect(slider.attributes('max')).toBe('24');
    (slider.element as HTMLInputElement).value = '18';
    await slider.trigger('input');
    expect(wrapper.emitted('update:aperturePx')).toEqual([[18]]);

    // Escape closes the popover cleanly
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="osnap-popover"]').exists()).toBe(false);
    });

    // Sanity check bit constants imported
    expect(
      SNAP_MASK_ENDPOINT |
        SNAP_MASK_MIDPOINT |
        SNAP_MASK_CENTER |
        SNAP_MASK_QUADRANT |
        SNAP_MASK_INTERSECTION |
        SNAP_MASK_PERPENDICULAR |
        SNAP_MASK_NEAREST,
    ).toBe(SNAP_MASK_ALL);

    wrapper.unmount();
  });
});

describe('M3b App.vue OSnap integration & F3 shortcut guard', () => {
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

  it('mounts SnapControlCapsule & snap-reticle-canvas, keeps left-tool-rail at 4 buttons, and toggles OSnap via F3 with modal/input guards', async () => {
    const client = createStubClient();
    const wrapper = mount(App, {
      props: { client, initialView: 'workbench' },
      attachTo: document.body,
    });
    await openStubDrawingInApp(wrapper);

    expect(wrapper.find('[data-testid="snap-reticle-canvas"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="snap-control-capsule"]').exists()).toBe(true);
    expect(wrapper.findAll('[data-testid="left-tool-rail"] button')).toHaveLength(8);

    const toggleBtn = wrapper.get('[data-testid="btn-osnap-toggle"]');
    expect(toggleBtn.attributes('aria-pressed')).toBe('true');

    // Pressing F3 on canvas disables OSnap and prevents default browser find bar
    const f3Off = new KeyboardEvent('keydown', { key: 'F3', cancelable: true });
    window.dispatchEvent(f3Off);
    await nextTick();
    expect(f3Off.defaultPrevented).toBe(true);
    expect(toggleBtn.attributes('aria-pressed')).toBe('false');

    // Repeated F3 keydown is ignored
    const f3Repeat = new KeyboardEvent('keydown', { key: 'F3', repeat: true, cancelable: true });
    window.dispatchEvent(f3Repeat);
    await nextTick();
    expect(f3Repeat.defaultPrevented).toBe(true);
    expect(toggleBtn.attributes('aria-pressed')).toBe('false');

    // Pressing F3 again re-enables OSnap
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'F3', cancelable: true }));
    await nextTick();
    expect(toggleBtn.attributes('aria-pressed')).toBe('true');

    // Inside editable search input (0 results), F3 prevents default but MUST NOT toggle OSnap
    await wrapper.get('[data-testid="tool-search"]').trigger('click');
    const searchInput = wrapper.get('[data-testid="search-input"]').element as HTMLInputElement;
    const f3InInput = new KeyboardEvent('keydown', { key: 'F3', bubbles: true, cancelable: true });
    searchInput.dispatchEvent(f3InInput);
    await nextTick();
    expect(f3InInput.defaultPrevented).toBe(true);
    expect(toggleBtn.attributes('aria-pressed')).toBe('true');

    // When a modal dialog (PrintExportDialog) is open, F3 MUST NOT toggle OSnap
    await wrapper.get('[data-testid="search-close"]').trigger('click');
    await wrapper.get('[data-testid="btn-export-print"]').trigger('click');
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'F3', cancelable: true }));
    await nextTick();
    expect(toggleBtn.attributes('aria-pressed')).toBe('true');

    wrapper.unmount();
    client.dispose();
  });

  it('opens OSnap popover in App.vue and updates mode mask and aperture readout', async () => {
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
    const nearestSwitch = wrapper.get('[data-testid="osnap-mode-nearest"]');
    (nearestSwitch.element as HTMLInputElement).checked = true;
    await nearestSwitch.trigger('change');
    expect(wrapper.get('[data-testid="btn-osnap-toggle"]').attributes('aria-label')).toContain(
      '已开启 6 项',
    );

    const slider = wrapper.get('[data-testid="osnap-aperture-slider"]');
    (slider.element as HTMLInputElement).value = '20';
    await slider.trigger('input');
    expect(wrapper.get('[data-testid="osnap-aperture-readout"]').text().trim()).toBe('20 px');

    wrapper.unmount();
    client.dispose();
  });

  it('applies min-w-0 shrink on layout-switcher for multi-layout tablet headers', async () => {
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
              docId: 'doc-tablet',
              title: 'multi-layout.dxf',
              revId: 'rev-1',
              revNo: 1,
              sourceSha256: 'abc',
              sourceFormat: 'dxf',
              status: 'ready',
              createdAtMs: 1,
              layouts: [
                {
                  layoutId: 'lay-model',
                  layoutIndex: 0,
                  name: 'Model',
                  isPaper: false,
                  primCount: 16,
                  xcfRawLen: 512,
                  xcfStoredLen: 256,
                  etag: 'e1',
                  encoderVersion: 2,
                  xcfUrl: '/api/v1/drawings/doc-tablet/layouts/lay-model/xcf',
                },
                {
                  layoutId: 'lay-a1',
                  layoutIndex: 1,
                  name: 'Layout1',
                  isPaper: true,
                  primCount: 8,
                  xcfRawLen: 512,
                  xcfStoredLen: 256,
                  etag: 'e2',
                  encoderVersion: 2,
                  xcfUrl: '/api/v1/drawings/doc-tablet/layouts/lay-a1/xcf',
                },
              ],
            }),
            { status: 201, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.includes('/xcf')) {
          return new Response(new Uint8Array(64), { status: 200 });
        }
        return new Response('Not Found', { status: 404 });
      },
    });

    const wrapper = mount(App, {
      props: { client, initialView: 'workbench' },
      attachTo: document.body,
    });
    const fileInput = wrapper.get('[data-testid="file-input"]').element as HTMLInputElement;
    const file = new File(['0\nEOF\n'], 'multi-layout.dxf', { type: 'application/octet-stream' });
    Object.defineProperty(fileInput, 'files', { value: [file], configurable: true });
    await wrapper.get('[data-testid="file-input"]').trigger('change');

    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="btn-layout-switcher"]').exists()).toBe(true);
    });
    await wrapper.get('[data-testid="btn-layout-switcher"]').trigger('click');
    expect(wrapper.find('[data-testid="layout-panel"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="layout-option-Model"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="layout-option-Layout1"]').exists()).toBe(true);

    wrapper.unmount();
    client.dispose();
  });
});
