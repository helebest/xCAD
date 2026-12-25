import { mount } from '@vue/test-utils';
import { describe, expect, it, vi } from 'vitest';
import { XCadClient } from '@xcad/sdk';
import App from './App.vue';
import { openStubDrawingInApp } from './test-workbench-stub';

function createDeferred<T>() {
  let resolve!: (val: T) => void;
  let reject!: (err: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function createMockClient(handlers: {
  healthOk?: boolean;
  uploadFail?: boolean | (() => boolean);
  onHealthCall?: () => void;
} = {}): XCadClient {
  return new XCadClient({
    baseUrl: 'http://127.0.0.1:8090',
    fetchImpl: async (input, init) => {
      const url = String(input);
      if (url.endsWith('/api/v1/health')) {
        handlers.onHealthCall?.();
        if (handlers.healthOk === false) {
          throw new Error('ECONNREFUSED');
        }
        return new Response(
          JSON.stringify({ status: 'ok', engine: 'xcad', xcfVersion: 1 }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
      if (url.endsWith('/api/v1/drawings') && init?.method === 'POST') {
        const shouldFailUpload =
          typeof handlers.uploadFail === 'function'
            ? handlers.uploadFail()
            : Boolean(handlers.uploadFail);
        if (shouldFailUpload) {
          return new Response(
            JSON.stringify({ error: 'bad_request', message: 'Unsupported CAD format' }),
            { status: 400, headers: { 'Content-Type': 'application/json' } },
          );
        }
        return new Response(
          JSON.stringify({
            docId: 'doc-1',
            title: 'sample.dxf',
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
                primCount: 12,
                xcfRawLen: 512,
                xcfStoredLen: 256,
                etag: 'e1',
                xcfUrl: '/api/v1/drawings/doc-1/layouts/lay-model/xcf',
              },
              {
                layoutId: 'lay-paper',
                layoutIndex: 1,
                name: 'Layout1',
                isPaper: true,
                primCount: 4,
                xcfRawLen: 512,
                xcfStoredLen: 256,
                etag: 'e2',
                xcfUrl: '/api/v1/drawings/doc-1/layouts/lay-paper/xcf',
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
}

describe('@xcad/web Workbench App', () => {
  it('mounts M1 detached capsule layout, refreshes server health on open without diagnostics disclosure, and persists 3 theme states', async () => {
    let healthCalls = 0;
    const client = createMockClient({
      healthOk: true,
      onHealthCall: () => {
        healthCalls += 1;
      },
    });
    const wrapper = mount(App, { props: { client, initialView: 'workbench' } });
    await openStubDrawingInApp(wrapper);

    // v2.0.0 left tool rail exposes exact 8 core workbench tools (OSnap lives exclusively in bottom capsule).
    const railButtons = wrapper.findAll('[data-testid="left-tool-rail"] button');
    expect(railButtons.length).toBe(8);

    // Coordinate readout displays placeholder before pointer enters canvas.
    expect(wrapper.get('[data-testid="coord-readout"]').text().trim()).toBe('X -- · Y --');

    // Explicit accessible names exist even when responsive labels collapse at < 1200px.
    expect(wrapper.get('[data-testid="btn-layout-switcher"]').attributes('aria-label')).toBe('布局');
    expect(wrapper.get('[data-testid="btn-layer-manager"]').attributes('aria-label')).toBe('图层');
    expect(wrapper.get('[data-testid="btn-display-settings"]').attributes('aria-label')).toBe('设置');

    await vi.waitFor(() => {
      expect(healthCalls).toBeGreaterThanOrEqual(1);
    });
    const callsBeforeOpen = healthCalls;

    // Open Display Settings panel -> refreshes server health in full mode without rendering system diagnostics disclosure.
    await wrapper.get('[data-testid="btn-display-settings"]').trigger('click');
    await vi.waitFor(() => {
      expect(healthCalls).toBeGreaterThan(callsBeforeOpen);
      expect(wrapper.find('[data-testid="toggle-lineweight"]').exists()).toBe(true);
    });
    expect(wrapper.find('[data-testid="diagnostics-disclosure"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="diag-sdk"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="diag-wasm"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="diag-server"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="diag-webgl"]').exists()).toBe(false);

    // Switch theme across light / gray / dark and verify explicit persistence in localStorage (no system option).
    await wrapper.get('[data-testid="theme-option-light"]').trigger('click');
    expect(document.documentElement.getAttribute('data-theme')).toBe('light');
    expect(localStorage.getItem('xcad-color-scheme')).toBe('light');

    await wrapper.get('[data-testid="theme-option-gray"]').trigger('click');
    expect(document.documentElement.getAttribute('data-theme')).toBe('gray');
    expect(localStorage.getItem('xcad-color-scheme')).toBe('gray');

    await wrapper.get('[data-testid="theme-option-dark"]').trigger('click');
    expect(document.documentElement.getAttribute('data-theme')).toBe('dark');
    expect(localStorage.getItem('xcad-color-scheme')).toBe('dark');
    expect(wrapper.find('[data-testid="theme-option-system"]').exists()).toBe(false);

    wrapper.unmount();
    client.dispose();
  });

  it('guards against async drawing/layout races and preserves active tab when a switch fails', async () => {
    const slowLayout1 = createDeferred<Response>();
    let uploadCounter = 0;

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
          uploadCounter += 1;
          const id = `doc-${uploadCounter}`;
          return new Response(
            JSON.stringify({
              docId: id,
              title: `plan-${uploadCounter}.dxf`,
              revId: `rev-${uploadCounter}`,
              revNo: 1,
              sourceSha256: 'abc',
              sourceFormat: 'dxf',
              status: 'ready',
              createdAtMs: uploadCounter,
              layouts: [
                {
                  layoutId: `${id}-model`,
                  layoutIndex: 0,
                  name: 'Model',
                  isPaper: false,
                  primCount: 5,
                  xcfRawLen: 64,
                  xcfStoredLen: 64,
                  etag: 'e1',
                  xcfUrl: `/api/v1/drawings/${id}/layouts/${id}-model/xcf`,
                },
                {
                  layoutId: `${id}-slow`,
                  layoutIndex: 1,
                  name: 'SlowLayout',
                  isPaper: true,
                  primCount: 5,
                  xcfRawLen: 64,
                  xcfStoredLen: 64,
                  etag: 'e2',
                  xcfUrl: `/api/v1/drawings/${id}/layouts/${id}-slow/xcf`,
                },
                {
                  layoutId: `${id}-fail`,
                  layoutIndex: 2,
                  name: 'BrokenLayout',
                  isPaper: true,
                  primCount: 5,
                  xcfRawLen: 64,
                  xcfStoredLen: 64,
                  etag: 'e3',
                  xcfUrl: `/api/v1/drawings/${id}/layouts/${id}-fail/xcf`,
                },
              ],
            }),
            { status: 201, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.includes('-slow/xcf')) {
          return slowLayout1.promise;
        }
        if (url.includes('-fail/xcf')) {
          return new Response(JSON.stringify({ message: 'XCF stream unavailable' }), {
            status: 500,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        return new Response(new Uint8Array(64), { status: 200 });
      },
    });

    const wrapper = mount(App, { props: { client, initialView: 'workbench' } });

    // Upload doc-1 and wait until Model is active.
    const inputEl = wrapper.get('[data-testid="file-input"]').element as HTMLInputElement;
    Object.defineProperty(inputEl, 'files', {
      value: [new File(['0\nEOF\n'], 'plan-1.dxf')],
      configurable: true,
    });
    await wrapper.get('[data-testid="file-input"]').trigger('change');
    await vi.waitFor(() => {
      expect(wrapper.get('[data-testid="layout-readout"]').text()).toBe('Model');
    });

    // Open LayoutPanel and click BrokenLayout (HTTP 500) -> error banner shows, active layout MUST remain Model!
    await wrapper.get('[data-testid="btn-layout-switcher"]').trigger('click');
    await wrapper.get('[data-testid="layout-option-BrokenLayout"]').trigger('click');
    await vi.waitFor(() => {
      expect(wrapper.get('[data-testid="error-banner"]').text()).toContain('XCF stream unavailable');
    });
    expect(wrapper.get('[data-testid="layout-readout"]').text()).toBe('Model');

    // Trigger slow SlowLayout, then immediately upload doc-2 (fast).
    // Even after SlowLayout finally resolves, doc-2's Model MUST stay active!
    await wrapper.get('[data-testid="layout-option-SlowLayout"]').trigger('click');
    Object.defineProperty(inputEl, 'files', {
      value: [new File(['0\nEOF\n'], 'plan-2.dxf')],
      configurable: true,
    });
    await wrapper.get('[data-testid="file-input"]').trigger('change');
    await vi.waitFor(() => {
      expect(wrapper.get('[data-testid="active-drawing-title"]').text()).toBe('plan-2.dxf');
    });

    slowLayout1.resolve(new Response(new Uint8Array(64), { status: 200 }));
    await new Promise((r) => setTimeout(r, 20));
    expect(wrapper.get('[data-testid="active-drawing-title"]').text()).toBe('plan-2.dxf');
    expect(wrapper.get('[data-testid="layout-readout"]').text()).toBe('Model');

    wrapper.unmount();
    client.dispose();
  });

  it('gracefully reports offline server health and malformed upload error banner', async () => {
    let failNextUpload = false;
    const client = createMockClient({ healthOk: false, uploadFail: () => failNextUpload });
    const wrapper = mount(App, { props: { client, initialView: 'workbench' } });

    // Empty workbench keeps DisplaySettingsPanel in theme-only mode (no canvas controls or diagnostics).
    await wrapper.get('[data-testid="btn-display-settings"]').trigger('click');
    expect(wrapper.find('[data-testid="toggle-lineweight"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="diagnostics-disclosure"]').exists()).toBe(false);

    // Loading a drawing switches DisplaySettingsPanel to full mode while keeping diagnostics omitted.
    await openStubDrawingInApp(wrapper);
    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="toggle-lineweight"]').exists()).toBe(true);
    });
    expect(wrapper.find('[data-testid="diagnostics-disclosure"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="diag-wasm"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="diag-server"]').exists()).toBe(false);

    failNextUpload = true;
    const inputEl = wrapper.get('[data-testid="file-input"]').element as HTMLInputElement;
    const badFile = new File(['not-a-cad-file'], 'broken.dwg', { type: 'application/octet-stream' });
    Object.defineProperty(inputEl, 'files', { value: [badFile], configurable: true });
    await wrapper.get('[data-testid="file-input"]').trigger('change');

    await vi.waitFor(() => {
      const banner = wrapper.get('[data-testid="error-banner"]');
      expect(banner.text()).toContain('Unsupported CAD format');
    });

    await wrapper.get('[data-testid="error-dismiss"]').trigger('click');
    expect(wrapper.find('[data-testid="error-banner"]').exists()).toBe(false);

    wrapper.unmount();
    client.dispose();
  });

  it('opens 2-item canvas context menu (测量/批注) in pan mode, closes on Escape, activates measure/markup, and exits zoom-window to pan on right-click', async () => {
    const client = createMockClient({ healthOk: true });
    const wrapper = mount(App, { props: { client, initialView: 'workbench' }, attachTo: document.body });
    await openStubDrawingInApp(wrapper);

    await wrapper.get('[data-testid="cad-canvas"]').trigger('contextmenu', {
      clientX: 200,
      clientY: 180,
    });
    const menu = wrapper.get('[data-testid="canvas-context-menu"]');
    expect(menu.find('[data-testid="ctx-measure"]').exists()).toBe(true);
    expect(menu.find('[data-testid="ctx-markup"]').exists()).toBe(true);
    expect(menu.find('[data-testid="ctx-fit"]').exists()).toBe(false);
    expect(menu.find('[data-testid="ctx-zoom-window"]').exists()).toBe(false);
    expect(menu.find('[data-testid="ctx-toggle-bg"]').exists()).toBe(false);
    expect(menu.find('[data-testid="ctx-layers"]').exists()).toBe(false);

    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }));
    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="canvas-context-menu"]').exists()).toBe(false);
    });

    // Clicking ctx-measure enters Measure mode
    await wrapper.get('[data-testid="cad-canvas"]').trigger('contextmenu', { clientX: 200, clientY: 180 });
    await wrapper.get('[data-testid="ctx-measure"]').trigger('click');
    expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="canvas-context-menu"]').exists()).toBe(false);

    // Right-click in idle Measure exits to Pan
    await wrapper.get('[data-testid="cad-canvas"]').trigger('contextmenu', { clientX: 200, clientY: 180 });
    expect(wrapper.find('[data-testid="measure-tool-subpanel"]').exists()).toBe(false);
    expect(wrapper.get('[data-testid="tool-pan"]').attributes('aria-pressed')).toBe('true');

    // Clicking ctx-markup enters Markup mode
    await wrapper.get('[data-testid="cad-canvas"]').trigger('contextmenu', { clientX: 200, clientY: 180 });
    await wrapper.get('[data-testid="ctx-markup"]').trigger('click');
    expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="canvas-context-menu"]').exists()).toBe(false);

    // Right-click in idle Markup exits to Pan
    await wrapper.get('[data-testid="cad-canvas"]').trigger('contextmenu', { clientX: 200, clientY: 180 });
    expect(wrapper.find('[data-testid="markup-tool-subpanel"]').exists()).toBe(false);
    expect(wrapper.get('[data-testid="tool-pan"]').attributes('aria-pressed')).toBe('true');

    // Zoom-window mode: right-click exits directly to Pan without opening context menu and blurs rail button
    const zoomBtn = wrapper.get('[data-testid="tool-zoom-window"]');
    (zoomBtn.element as HTMLButtonElement).focus();
    await zoomBtn.trigger('click');
    expect(zoomBtn.attributes('aria-pressed')).toBe('true');
    await wrapper.get('[data-testid="cad-canvas"]').trigger('contextmenu', { clientX: 240, clientY: 200 });
    expect(wrapper.find('[data-testid="canvas-context-menu"]').exists()).toBe(false);
    expect(wrapper.get('[data-testid="tool-zoom-window"]').attributes('aria-pressed')).toBe('false');
    expect(wrapper.get('[data-testid="tool-pan"]').attributes('aria-pressed')).toBe('true');
    expect(document.activeElement).not.toBe(zoomBtn.element);

    wrapper.unmount();
    client.dispose();
  });
});
