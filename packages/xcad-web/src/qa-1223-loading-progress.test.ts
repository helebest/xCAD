import { flushPromises, mount } from '@vue/test-utils';
import {
  XCadClient,
  type DrawingDetailDto,
  type ViewerSceneSummary,
} from '@xcad/sdk';
import { describe, expect, it, vi } from 'vitest';

interface FakeViewerController {
  loadSceneBuffer: (sceneKey: string) => Promise<ViewerSceneSummary>;
  switchSceneCalls: string[];
}

let activeFakeViewerController: FakeViewerController | null = null;

vi.mock('@xcad/sdk', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@xcad/sdk')>();
  class TestableXCadViewer extends actual.XCadViewer {
    constructor(canvas: HTMLCanvasElement, options?: ConstructorParameters<typeof actual.XCadViewer>[1]) {
      if (activeFakeViewerController) {
        const controller = activeFakeViewerController;
        const fakeScenes = new Map<string, ViewerSceneSummary>();
        const fakeCamera = new actual.CadCamera();
        let fakeDisposed = false;
        const impl: Record<string, unknown> = {
          isDisposed: () => fakeDisposed,
          dispose: () => {
            fakeDisposed = true;
          },
          loadSceneBuffer: async (sceneKey: string) => {
            const summary = await controller.loadSceneBuffer(sceneKey);
            fakeScenes.set(sceneKey, summary);
            return summary;
          },
          switchScene: (sceneKey: string) => {
            controller.switchSceneCalls.push(sceneKey);
            return fakeScenes.get(sceneKey) ?? null;
          },
          getTileProgress: () => ({
            totalTiles: 0,
            mountedTiles: 0,
            inFlightTiles: 0,
            pendingTiles: 0,
          }),
          getCamera: () => fakeCamera,
          getViewportSize: () => ({ width: 1280, height: 800 }),
          getCompareOverlayState: () => ({ mode: 'none' as const, diff: null, overlay: null }),
          getWatermark: () => ({ enabled: false, text: '', opacity: 0.16, angleDeg: -28 }),
          closeScene: (sceneKey: string) => {
            fakeScenes.delete(sceneKey);
          },
          renderThumbnailBitmap: async () => null,
        };
        return new Proxy(impl, {
          get(target, prop, receiver) {
            if (typeof prop === 'string' && prop in target) {
              return Reflect.get(target, prop, receiver);
            }
            if (prop === 'then') return undefined;
            return () => undefined;
          },
        }) as unknown as TestableXCadViewer;
      }
      super(canvas, options);
    }
  }
  return {
    ...actual,
    XCadViewer: TestableXCadViewer,
  };
});

import App from './App.vue';

type DownloadProgressCallback = (loadedBytes: number, totalBytes: number | null) => void;

function createDeferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function makeLargeDrawingDetail(docId = 'doc-large-1'): DrawingDetailDto {
  return {
    docId,
    title: 'xcad-hvac-floorplan-sheet-01.dwg',
    revId: `rev-${docId}-v1`,
    revNo: 1,
    sourceSha256: `sha-${docId}`,
    sourceFormat: 'dwg',
    status: 'ready',
    createdAtMs: 1_700_000_000_000,
    layouts: [
      {
        layoutId: `lay-${docId}-model`,
        layoutIndex: 0,
        name: 'Model',
        isPaper: false,
        primCount: 612480,
        xcfRawLen: 30_198_989,
        xcfStoredLen: 30_198_989,
        etag: `etag-${docId}-model`,
        xcfUrl: `/api/v1/drawings/${docId}/layouts/lay-${docId}-model/xcf`,
      },
      {
        layoutId: `lay-${docId}-hvac`,
        layoutIndex: 1,
        name: '一层暖通管线平面布局',
        isPaper: true,
        primCount: 412300,
        xcfRawLen: 30_198_989,
        xcfStoredLen: 30_198_989,
        etag: `etag-${docId}-hvac`,
        xcfUrl: `/api/v1/drawings/${docId}/layouts/lay-${docId}-hvac/xcf`,
      },
    ],
  };
}

describe('QA 1223 — Review Workbench centered frosted-glass loading progress card', () => {
  it('shows TTFB indeterminate card on cold-start ?docId=, streams determinate MB progress (15%->85%), and preserves loading-indicator uniqueness', async () => {
    const prevSearch = window.location.search;
    window.history.replaceState({}, '', '/?docId=doc-large-1');

    const detail = makeLargeDrawingDetail('doc-large-1');
    const detailDeferred = createDeferred<Response>();
    const xcfDeferred = createDeferred<ArrayBuffer>();
    let capturedProgressCb: DownloadProgressCallback | undefined;

    const client = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      fetchImpl: async (input) => {
        const url = String(input);
        if (url.endsWith('/api/v1/health')) {
          return new Response(
            JSON.stringify({ status: 'ok', engine: 'xcad', xcfVersion: 1 }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/drawings/doc-large-1')) {
          return detailDeferred.promise;
        }
        if (url.includes('/revisions') || url.includes('/annotations') || url.includes('/bookmarks')) {
          return new Response(JSON.stringify([]), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        return new Response('Not Found', { status: 404 });
      },
    });

    vi.spyOn(client, 'fetchLayoutXcf').mockImplementation(
      async (
        _xcfUrl: string,
        _maxRetries?: number,
        _signal?: AbortSignal,
        onDownloadProgress?: DownloadProgressCallback,
      ) => {
        capturedProgressCb = onDownloadProgress;
        return xcfDeferred.promise;
      },
    );

    try {
      const wrapper = mount(App, { props: { client }, attachTo: document.body });
      await flushPromises();

      // State 1 (TTFB / Indeterminate) while cold-loading ?docId=
      expect(wrapper.findAll('[data-testid="loading-indicator"]')).toHaveLength(1);
      expect(wrapper.find('[data-testid="workbench-loading-card"]').exists()).toBe(false);
      const card = wrapper.get('[data-testid="loading-indicator"]');
      expect(card.classes()).toContain('z-[28]');
      expect(card.classes()).toContain('pointer-events-none');
      expect(card.classes()).toContain('bg-surface-elevated');
      expect(card.classes()).toContain('rounded-lg');
      expect(card.text()).toContain('正在加载图纸');
      expect(wrapper.get('[data-testid="loading-card-status"]').text().trim()).toBe('准备中');
      expect(wrapper.get('[data-testid="loading-card-caption"]').text().trim()).toBe(
        '服务端正在按需矢量化布局图元',
      );
      expect(wrapper.get('[data-testid="loading-card-telemetry"]').text().trim()).toBe('TTFB 等待');

      const bar = wrapper.get('[data-testid="loading-card-progressbar"]');
      expect(bar.attributes('role')).toBe('progressbar');
      expect(bar.attributes('aria-valuemin')).toBe('0');
      expect(bar.attributes('aria-valuemax')).toBe('100');
      expect(bar.attributes('aria-valuenow')).toBeUndefined();
      expect((wrapper.get('[data-testid="loading-card-fill"]').element as HTMLElement).style.width).toBe(
        '38%',
      );

      // Metadata resolves -> XCF fetch starts with drawing title & streaming callback
      detailDeferred.resolve(
        new Response(JSON.stringify(detail), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        }),
      );
      await vi.waitFor(() => {
        expect(capturedProgressCb).toBeTypeOf('function');
      });
      expect(wrapper.get('[data-testid="loading-card-title"]').text()).toContain(
        '正在加载图纸：xcad-hvac-floorplan-sheet-01.dwg',
      );

      // State 2 (Determinate Streaming): 18.4 / 28.8 MB -> ~60% mapped inside [15%, 85%]
      const totalBytes = Math.round(28.8 * 1_048_576);
      const loadedBytes = Math.round(18.4 * 1_048_576);
      capturedProgressCb?.(loadedBytes, totalBytes);
      await flushPromises();

      const expectedPct = Math.round(15 + (loadedBytes / totalBytes) * 70);
      expect(wrapper.get('[data-testid="loading-card-status"]').text().trim()).toBe(`${expectedPct}%`);
      expect(bar.attributes('aria-valuenow')).toBe(String(expectedPct));
      expect((wrapper.get('[data-testid="loading-card-fill"]').element as HTMLElement).style.width).toBe(
        `${expectedPct}%`,
      );
      expect(wrapper.get('[data-testid="loading-card-caption"]').text().trim()).toBe(
        '正在流式传输几何图元块',
      );
      expect(wrapper.get('[data-testid="loading-card-telemetry"]').text().trim()).toBe('18.4 / 28.8 MB');

      // Completion unmounts progress card cleanly
      xcfDeferred.resolve(new Uint8Array(64).buffer);
      await vi.waitFor(() => {
        expect(wrapper.findAll('[data-testid="loading-indicator"]')).toHaveLength(0);
        expect(wrapper.find('[data-testid="workbench-loading-card"]').exists()).toBe(false);
      });

      wrapper.unmount();
    } finally {
      client.dispose();
      window.history.replaceState({}, '', prevSearch ? `/${prevSearch}` : '/');
    }
  });

  it('renders workbench-loading-card (keeping loading-indicator count === 1) on uncached layout switch, handles totalBytes === null, and cancels cleanly when re-selecting active Model mid-load', async () => {
    const prevSearch = window.location.search;
    window.history.replaceState({}, '', '/?docId=doc-large-2');

    const detail = makeLargeDrawingDetail('doc-large-2');
    const hvacDeferred = createDeferred<ArrayBuffer>();
    let hvacProgressCb: DownloadProgressCallback | undefined;

    const client = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      fetchImpl: async (input) => {
        const url = String(input);
        if (url.endsWith('/api/v1/health')) {
          return new Response(
            JSON.stringify({ status: 'ok', engine: 'xcad', xcfVersion: 1 }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/drawings/doc-large-2')) {
          return new Response(JSON.stringify(detail), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        if (url.includes('/revisions') || url.includes('/annotations') || url.includes('/bookmarks')) {
          return new Response(JSON.stringify([]), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        return new Response('Not Found', { status: 404 });
      },
    });

    vi.spyOn(client, 'fetchLayoutXcf').mockImplementation(
      async (
        xcfUrl: string,
        _maxRetries?: number,
        _signal?: AbortSignal,
        onDownloadProgress?: DownloadProgressCallback,
      ) => {
        if (xcfUrl.includes('lay-doc-large-2-hvac')) {
          hvacProgressCb = onDownloadProgress;
          return hvacDeferred.promise;
        }
        return new Uint8Array(64).buffer;
      },
    );

    try {
      const wrapper = mount(App, { props: { client }, attachTo: document.body });
      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="btn-layout-switcher"]').exists()).toBe(true);
        expect(wrapper.findAll('[data-testid="loading-indicator"]')).toHaveLength(0);
      });

      // Open LayoutPanel (z-30) and click uncached HVAC layout
      await wrapper.get('[data-testid="btn-layout-switcher"]').trigger('click');
      await flushPromises();
      expect(wrapper.get('[data-testid="layout-panel"]').classes()).toContain('z-30');

      await wrapper.get('[data-testid="layout-option-一层暖通管线平面布局"]').trigger('click');
      await vi.waitFor(() => {
        expect(hvacProgressCb).toBeTypeOf('function');
      });

      // Strictly 1 loading-indicator (bottom bar) + centered workbench-loading-card (z-[28])
      expect(wrapper.findAll('[data-testid="loading-indicator"]')).toHaveLength(1);
      const card = wrapper.get('[data-testid="workbench-loading-card"]');
      expect(card.classes()).toContain('z-[28]');
      expect(card.classes()).toContain('pointer-events-none');
      expect(wrapper.get('[data-testid="loading-card-title"]').text()).toBe(
        '正在切换布局：一层暖通管线平面布局',
      );
      expect(wrapper.get('[data-testid="loading-card-status"]').text().trim()).toBe('准备中');

      // Unknown Content-Length (totalBytes === null) shows loaded MB while keeping indeterminate 38%
      hvacProgressCb?.(Math.round(9.5 * 1_048_576), null);
      await flushPromises();
      expect(wrapper.get('[data-testid="loading-card-status"]').text().trim()).toBe('准备中');
      expect(
        wrapper.get('[data-testid="loading-card-progressbar"]').attributes('aria-valuenow'),
      ).toBeUndefined();
      expect((wrapper.get('[data-testid="loading-card-fill"]').element as HTMLElement).style.width).toBe(
        '38%',
      );
      expect(wrapper.get('[data-testid="loading-card-caption"]').text().trim()).toBe(
        '正在流式传输几何图元块',
      );
      expect(wrapper.get('[data-testid="loading-card-telemetry"]').text().trim()).toBe('9.5 MB');

      // LayoutPanel stays interactive above card -> clicking active Model cancels slow switch immediately
      await wrapper.get('[data-testid="layout-option-Model"]').trigger('click');
      await flushPromises();
      expect(wrapper.find('[data-testid="workbench-loading-card"]').exists()).toBe(false);
      expect(wrapper.findAll('[data-testid="loading-indicator"]')).toHaveLength(0);

      // Resolving the stale HVAC request later must NOT hijack active layout or re-open loading card
      hvacDeferred.resolve(new Uint8Array(64).buffer);
      await flushPromises();
      expect(wrapper.get('[data-testid="layout-option-Model"]').attributes('aria-selected')).toBe(
        'true',
      );
      expect(wrapper.find('[data-testid="workbench-loading-card"]').exists()).toBe(false);

      wrapper.unmount();
    } finally {
      client.dispose();
      window.history.replaceState({}, '', prevSearch ? `/${prevSearch}` : '/');
    }
  });

  it('transitions to 92% decode/WebGL2 mount stage before loadSceneBuffer and never flashes loading card on cached layout switch', async () => {
    const prevSearch = window.location.search;
    window.history.replaceState({}, '', '/?docId=doc-cache-3');

    const detail = makeLargeDrawingDetail('doc-cache-3');
    detail.layouts[1]!.primCount = 0; // verify stale 'TTFB 等待' is cleared when primCount is unknown

    const makeSummary = (primCount: number): ViewerSceneSummary => ({
      head: {
        wcsExtents: [0, 0, 1000, 1000],
        originF64: [0, 0],
        ltscale: 1,
        insUnits: 4,
        measurement: 1,
        layoutKind: 0,
        psltscale: 1,
        bgHint: 0,
      },
      layouts: [],
      layers: [],
      viewports: [],
      counts: {
        lines: primCount,
        tris: 0,
        texts: 0,
        entities: 0,
        clipVerts: 0,
      },
    });

    const decodeDeferred = createDeferred<ViewerSceneSummary>();
    const switchSceneCalls: string[] = [];
    activeFakeViewerController = {
      switchSceneCalls,
      loadSceneBuffer: async (sceneKey: string) => {
        if (sceneKey.includes('lay-doc-cache-3-hvac')) {
          return decodeDeferred.promise;
        }
        return makeSummary(612480);
      },
    };

    const client = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      fetchImpl: async (input) => {
        const url = String(input);
        if (url.endsWith('/api/v1/health')) {
          return new Response(
            JSON.stringify({ status: 'ok', engine: 'xcad', xcfVersion: 1 }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/drawings/doc-cache-3')) {
          return new Response(JSON.stringify(detail), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        if (url.includes('/revisions') || url.includes('/annotations') || url.includes('/bookmarks')) {
          return new Response(JSON.stringify([]), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        return new Response('Not Found', { status: 404 });
      },
    });

    const fetchSpy = vi
      .spyOn(client, 'fetchLayoutXcf')
      .mockImplementation(async () => new Uint8Array(64).buffer);

    try {
      const wrapper = mount(App, { props: { client }, attachTo: document.body });
      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="btn-layout-switcher"]').exists()).toBe(true);
        expect(wrapper.findAll('[data-testid="loading-indicator"]')).toHaveLength(0);
      });
      expect(fetchSpy).toHaveBeenCalledTimes(1);

      // Open LayoutPanel and switch to uncached HVAC layout -> enters State 3 (92% decode/mount)
      await wrapper.get('[data-testid="btn-layout-switcher"]').trigger('click');
      await flushPromises();
      await wrapper.get('[data-testid="layout-option-一层暖通管线平面布局"]').trigger('click');

      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="workbench-loading-card"]').exists()).toBe(true);
        expect(wrapper.get('[data-testid="loading-card-status"]').text().trim()).toBe('92%');
      });
      expect(
        wrapper.get('[data-testid="loading-card-progressbar"]').attributes('aria-valuenow'),
      ).toBe('92');
      expect((wrapper.get('[data-testid="loading-card-fill"]').element as HTMLElement).style.width).toBe(
        '92%',
      );
      expect(wrapper.get('[data-testid="loading-card-caption"]').text().trim()).toBe(
        '正在构建 WebGL2 几何缓冲与捕捉索引',
      );
      // Must NOT show stale 'TTFB 等待' during Stage 3 decode when primCount === 0
      expect(wrapper.find('[data-testid="loading-card-telemetry"]').exists()).toBe(false);

      // Finish decode -> card unmounts cleanly and HVAC layout becomes active
      decodeDeferred.resolve(makeSummary(412300));
      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="workbench-loading-card"]').exists()).toBe(false);
        expect(wrapper.findAll('[data-testid="loading-indicator"]')).toHaveLength(0);
        expect(
          wrapper
            .get('[data-testid="layout-option-一层暖通管线平面布局"]')
            .attributes('aria-selected'),
        ).toBe('true');
      });
      expect(fetchSpy).toHaveBeenCalledTimes(2);

      // State 4 (Cache Hit Exemption): switching back to cached Model must NEVER flash loading card
      let sawLoadingCardFlash = false;
      const observer = new MutationObserver(() => {
        if (
          document.querySelector('[data-testid="workbench-loading-card"]') ||
          document.querySelector('[data-testid="loading-indicator"]')
        ) {
          sawLoadingCardFlash = true;
        }
      });
      observer.observe(document.body, { childList: true, subtree: true });

      await wrapper.get('[data-testid="layout-option-Model"]').trigger('click');
      await flushPromises();
      observer.disconnect();

      expect(sawLoadingCardFlash).toBe(false);
      expect(fetchSpy).toHaveBeenCalledTimes(2);
      expect(wrapper.get('[data-testid="layout-option-Model"]').attributes('aria-selected')).toBe(
        'true',
      );
      expect(switchSceneCalls.some((k) => k.includes('lay-doc-cache-3-model'))).toBe(true);

      wrapper.unmount();
    } finally {
      activeFakeViewerController = null;
      client.dispose();
      window.history.replaceState({}, '', prevSearch ? `/${prevSearch}` : '/');
    }
  });

  it('dismisses progress card on layout-switch failure, surfaces border-status-danger error-banner, and keeps active drawing intact', async () => {
    const prevSearch = window.location.search;
    window.history.replaceState({}, '', '/?docId=doc-err-4');

    const detail = makeLargeDrawingDetail('doc-err-4');
    const hvacDeferred = createDeferred<ArrayBuffer>();

    const client = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      fetchImpl: async (input) => {
        const url = String(input);
        if (url.endsWith('/api/v1/health')) {
          return new Response(
            JSON.stringify({ status: 'ok', engine: 'xcad', xcfVersion: 1 }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/drawings/doc-err-4')) {
          return new Response(JSON.stringify(detail), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        if (url.includes('/revisions') || url.includes('/annotations') || url.includes('/bookmarks')) {
          return new Response(JSON.stringify([]), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        return new Response('Not Found', { status: 404 });
      },
    });

    vi.spyOn(client, 'fetchLayoutXcf').mockImplementation(async (xcfUrl: string) => {
      if (xcfUrl.includes('lay-doc-err-4-hvac')) {
        return hvacDeferred.promise;
      }
      return new Uint8Array(64).buffer;
    });

    try {
      const wrapper = mount(App, { props: { client }, attachTo: document.body });
      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="btn-layout-switcher"]').exists()).toBe(true);
        expect(wrapper.findAll('[data-testid="loading-indicator"]')).toHaveLength(0);
      });

      await wrapper.get('[data-testid="btn-layout-switcher"]').trigger('click');
      await flushPromises();
      await wrapper.get('[data-testid="layout-option-一层暖通管线平面布局"]').trigger('click');

      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="workbench-loading-card"]').exists()).toBe(true);
      });

      // Fail with HTTP 404 -> dismiss card, show error-banner, keep active Model drawing intact
      hvacDeferred.reject(new Error('HTTP 404 未找到对应 XCF 资源'));
      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="workbench-loading-card"]').exists()).toBe(false);
        expect(wrapper.findAll('[data-testid="loading-indicator"]')).toHaveLength(0);
        expect(wrapper.find('[data-testid="error-banner"]').exists()).toBe(true);
      });

      const banner = wrapper.get('[data-testid="error-banner"]');
      expect(banner.classes()).toContain('border-status-danger');
      expect(banner.text()).toContain('HTTP 404 未找到对应 XCF 资源');
      expect(wrapper.find('[data-testid="empty-prompt"]').exists()).toBe(false);
      expect(wrapper.get('[data-testid="layout-option-Model"]').attributes('aria-selected')).toBe(
        'true',
      );

      wrapper.unmount();
    } finally {
      client.dispose();
      window.history.replaceState({}, '', prevSearch ? `/${prevSearch}` : '/');
    }
  });

  it('shows centered progress card with streaming MB readout when opening an uncached drawing from 图纸库', async () => {
    const prevSearch = window.location.search;
    window.history.replaceState({}, '', '/');

    const detail = makeLargeDrawingDetail('doc-lib-5');
    const xcfDeferred = createDeferred<ArrayBuffer>();
    let capturedProgressCb: DownloadProgressCallback | undefined;

    const client = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      fetchImpl: async (input) => {
        const url = String(input);
        if (url.endsWith('/api/v1/health')) {
          return new Response(
            JSON.stringify({ status: 'ok', engine: 'xcad', xcfVersion: 1 }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/drawings')) {
          return new Response(
            JSON.stringify([
              {
                docId: detail.docId,
                title: detail.title,
                revId: detail.revId,
                revNo: detail.revNo,
                sourceFormat: detail.sourceFormat,
                status: detail.status,
                createdAtMs: detail.createdAtMs,
                layoutCount: detail.layouts.length,
                fileSizeBytes: 30_198_989,
              },
            ]),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/drawings/doc-lib-5')) {
          return new Response(JSON.stringify(detail), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        if (url.includes('/revisions') || url.includes('/annotations') || url.includes('/bookmarks')) {
          return new Response(JSON.stringify([]), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        return new Response('Not Found', { status: 404 });
      },
    });

    vi.spyOn(client, 'fetchLayoutXcf').mockImplementation(
      async (
        _xcfUrl: string,
        _maxRetries?: number,
        _signal?: AbortSignal,
        onDownloadProgress?: DownloadProgressCallback,
      ) => {
        capturedProgressCb = onDownloadProgress;
        return xcfDeferred.promise;
      },
    );

    try {
      const wrapper = mount(App, { props: { client }, attachTo: document.body });
      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="library-open-doc-lib-5"]').exists()).toBe(true);
      });

      await wrapper.get('[data-testid="library-open-doc-lib-5"]').trigger('click');
      await vi.waitFor(() => {
        expect(capturedProgressCb).toBeTypeOf('function');
        expect(wrapper.findAll('[data-testid="loading-indicator"]')).toHaveLength(1);
      });

      expect(wrapper.get('[data-testid="loading-card-title"]').text()).toBe(
        '正在加载图纸：xcad-hvac-floorplan-sheet-01.dwg',
      );
      capturedProgressCb?.(Math.round(12.0 * 1_048_576), Math.round(25.0 * 1_048_576));
      await flushPromises();
      expect(wrapper.get('[data-testid="loading-card-telemetry"]').text().trim()).toBe(
        '12.0 / 25.0 MB',
      );
      expect(wrapper.get('[data-testid="loading-card-status"]').text().trim()).toBe('49%');

      xcfDeferred.resolve(new Uint8Array(64).buffer);
      await vi.waitFor(() => {
        expect(wrapper.findAll('[data-testid="loading-indicator"]')).toHaveLength(0);
        expect(wrapper.find('[data-testid="btn-layout-switcher"]').exists()).toBe(true);
      });

      wrapper.unmount();
    } finally {
      client.dispose();
      window.history.replaceState({}, '', prevSearch ? `/${prevSearch}` : '/');
    }
  });

  it('shows centered workbench-loading-card during revision switch (handleSelectRevision) and preserves loading-indicator count === 1', async () => {
    const prevSearch = window.location.search;
    window.history.replaceState({}, '', '/?docId=doc-rev-6&features=revisions');

    const v1 = makeLargeDrawingDetail('doc-rev-6');
    const v2: DrawingDetailDto = {
      ...makeLargeDrawingDetail('doc-rev-6'),
      revId: 'rev-doc-rev-6-v2',
      revNo: 2,
      layouts: [
        {
          layoutId: 'lay-doc-rev-6-v2-model',
          layoutIndex: 0,
          name: 'Model',
          isPaper: false,
          primCount: 620000,
          xcfRawLen: 31_457_280,
          xcfStoredLen: 31_457_280,
          etag: 'etag-v2-model',
          xcfUrl: '/api/v1/drawings/doc-rev-6/layouts/lay-doc-rev-6-v2-model/xcf',
        },
      ],
    };
    const v2XcfDeferred = createDeferred<ArrayBuffer>();
    let v2ProgressCb: DownloadProgressCallback | undefined;

    const client = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      fetchImpl: async (input) => {
        const url = String(input);
        if (url.endsWith('/api/v1/health')) {
          return new Response(
            JSON.stringify({ status: 'ok', engine: 'xcad', xcfVersion: 1 }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/drawings/doc-rev-6/revisions')) {
          return new Response(
            JSON.stringify([
              {
                docId: 'doc-rev-6',
                revId: v2.revId,
                revNo: 2,
                sourceFormat: 'dwg',
                status: 'ready',
                createdAtMs: 1_700_000_100_000,
              },
              {
                docId: 'doc-rev-6',
                revId: v1.revId,
                revNo: 1,
                sourceFormat: 'dwg',
                status: 'ready',
                createdAtMs: 1_700_000_000_000,
              },
            ]),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.includes('/api/v1/drawings/doc-rev-6?revId=rev-doc-rev-6-v2')) {
          return new Response(JSON.stringify(v2), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        if (url.endsWith('/api/v1/drawings/doc-rev-6')) {
          return new Response(JSON.stringify(v1), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        if (url.includes('/annotations') || url.includes('/bookmarks')) {
          return new Response(JSON.stringify([]), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        return new Response('Not Found', { status: 404 });
      },
    });

    vi.spyOn(client, 'fetchLayoutXcf').mockImplementation(
      async (
        xcfUrl: string,
        _maxRetries?: number,
        _signal?: AbortSignal,
        onDownloadProgress?: DownloadProgressCallback,
      ) => {
        if (xcfUrl.includes('lay-doc-rev-6-v2-model')) {
          v2ProgressCb = onDownloadProgress;
          return v2XcfDeferred.promise;
        }
        return new Uint8Array(64).buffer;
      },
    );

    try {
      const wrapper = mount(App, { props: { client }, attachTo: document.body });
      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="btn-revision-history"]').exists()).toBe(true);
        expect(wrapper.findAll('[data-testid="loading-indicator"]')).toHaveLength(0);
      });

      await wrapper.get('[data-testid="btn-revision-history"]').trigger('click');
      await vi.waitFor(() => {
        expect(document.querySelector('[data-testid="revision-item-v2"]')).not.toBeNull();
      });

      (document.querySelector('[data-testid="revision-item-v2"]') as HTMLElement).click();
      await vi.waitFor(() => {
        expect(v2ProgressCb).toBeTypeOf('function');
        expect(wrapper.find('[data-testid="workbench-loading-card"]').exists()).toBe(true);
      });

      expect(wrapper.findAll('[data-testid="loading-indicator"]')).toHaveLength(1);
      expect(wrapper.get('[data-testid="loading-card-title"]').text()).toContain('[v2]');

      v2ProgressCb?.(Math.round(15.0 * 1_048_576), Math.round(30.0 * 1_048_576));
      await flushPromises();
      expect(wrapper.get('[data-testid="loading-card-status"]').text().trim()).toBe('50%');

      v2XcfDeferred.resolve(new Uint8Array(64).buffer);
      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="workbench-loading-card"]').exists()).toBe(false);
        expect(wrapper.findAll('[data-testid="loading-indicator"]')).toHaveLength(0);
      });

      wrapper.unmount();
    } finally {
      client.dispose();
      window.history.replaceState({}, '', prevSearch ? `/${prevSearch}` : '/');
    }
  });

  it('clears isLoadingDrawing and WorkbenchLoadingCard cleanly after background revision refresh from 图纸库 (P1 regression)', async () => {
    const prevSearch = window.location.search;
    window.history.replaceState({}, '', '/?docId=doc-bg-7');

    const v1 = makeLargeDrawingDetail('doc-bg-7');
    const v2: DrawingDetailDto = {
      ...makeLargeDrawingDetail('doc-bg-7'),
      revId: 'rev-doc-bg-7-v2',
      revNo: 2,
      layouts: [
        {
          layoutId: 'lay-doc-bg-7-v2-model',
          layoutIndex: 0,
          name: 'Model',
          isPaper: false,
          primCount: 640000,
          xcfRawLen: 31_457_280,
          xcfStoredLen: 31_457_280,
          etag: 'etag-bg-v2-model',
          xcfUrl: '/api/v1/drawings/doc-bg-7/layouts/lay-doc-bg-7-v2-model/xcf',
        },
      ],
    };
    const v2XcfDeferred = createDeferred<ArrayBuffer>();
    let v2XcfRequested = false;

    const client = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      fetchImpl: async (input, init) => {
        const url = String(input);
        const method = (init?.method ?? 'GET').toUpperCase();
        if (url.endsWith('/api/v1/health')) {
          return new Response(
            JSON.stringify({ status: 'ok', engine: 'xcad', xcfVersion: 1 }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/drawings')) {
          return new Response(
            JSON.stringify([
              {
                docId: v1.docId,
                title: v1.title,
                latestRevId: v1.revId,
                createdAtMs: v1.createdAtMs,
                updatedAtMs: v1.createdAtMs,
                fileSizeBytes: 30_198_989,
              },
            ]),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/drawings/doc-bg-7/revisions') && method === 'POST') {
          return new Response(JSON.stringify(v2), {
            status: 201,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        if (url.endsWith('/api/v1/drawings/doc-bg-7')) {
          return new Response(JSON.stringify(v1), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        if (url.includes('/revisions') || url.includes('/annotations') || url.includes('/bookmarks')) {
          return new Response(JSON.stringify([]), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        return new Response('Not Found', { status: 404 });
      },
    });

    vi.spyOn(client, 'fetchLayoutXcf').mockImplementation(async (xcfUrl: string) => {
      if (xcfUrl.includes('lay-doc-bg-7-v2-model')) {
        v2XcfRequested = true;
        return v2XcfDeferred.promise;
      }
      return new Uint8Array(64).buffer;
    });

    try {
      const wrapper = mount(App, { props: { client }, attachTo: document.body });
      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="btn-layout-switcher"]').exists()).toBe(true);
        expect(wrapper.findAll('[data-testid="loading-indicator"]')).toHaveLength(0);
      });

      // Go to 图纸库 and update active drawing to v2
      await wrapper.get('[data-testid="nav-tab-library"]').trigger('click');
      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="library-more-doc-bg-7"]').exists()).toBe(true);
      });

      await wrapper.get('[data-testid="library-more-doc-bg-7"]').trigger('click');
      await flushPromises();
      (
        document.body.querySelector(
          '[data-testid="library-update-version-doc-bg-7"]',
        ) as HTMLButtonElement
      ).click();
      await flushPromises();

      const inputEl = wrapper.get('[data-testid="upload-dialog-file-input"]')
        .element as HTMLInputElement;
      Object.defineProperty(inputEl, 'files', {
        value: [new File(['0\nSECTION\n0\nEOF\n'], 'xcad-hvac-floorplan-sheet-01-v2.dxf')],
        configurable: true,
      });
      await wrapper.get('[data-testid="upload-dialog-file-input"]').trigger('change');
      await vi.waitFor(() => {
        expect(
          (wrapper.get('[data-testid="btn-confirm-upload"]').element as HTMLButtonElement).disabled,
        ).toBe(false);
      });

      // Confirm update -> triggers background activateDrawingLayout for v2
      await wrapper.get('[data-testid="btn-confirm-upload"]').trigger('click');
      await vi.waitFor(() => {
        expect(v2XcfRequested).toBe(true);
      });

      // Resolve background XCF fetch and switch back to 审阅台 -> loading card MUST NOT be stuck!
      v2XcfDeferred.resolve(new Uint8Array(64).buffer);
      await flushPromises();

      await wrapper.get('[data-testid="nav-tab-workbench"]').trigger('click');
      await flushPromises();

      expect(wrapper.find('[data-testid="workbench-loading-card"]').exists()).toBe(false);
      expect(wrapper.findAll('[data-testid="loading-indicator"]')).toHaveLength(0);

      wrapper.unmount();
    } finally {
      client.dispose();
      window.history.replaceState({}, '', prevSearch ? `/${prevSearch}` : '/');
    }
  });

  it('releases loading state when closing the last open drawing while a background revision refresh is in flight', async () => {
    const prevSearch = window.location.search;
    window.history.replaceState({}, '', '/?docId=doc-close-8');

    const v1 = makeLargeDrawingDetail('doc-close-8');
    const v2: DrawingDetailDto = {
      ...makeLargeDrawingDetail('doc-close-8'),
      revId: 'rev-doc-close-8-v2',
      revNo: 2,
      layouts: [
        {
          layoutId: 'lay-doc-close-8-v2-model',
          layoutIndex: 0,
          name: 'Model',
          isPaper: false,
          primCount: 640000,
          xcfRawLen: 31_457_280,
          xcfStoredLen: 31_457_280,
          etag: 'etag-close-v2-model',
          xcfUrl: '/api/v1/drawings/doc-close-8/layouts/lay-doc-close-8-v2-model/xcf',
        },
      ],
    };
    const v2XcfDeferred = createDeferred<ArrayBuffer>();
    let v2XcfRequested = false;

    const client = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      fetchImpl: async (input, init) => {
        const url = String(input);
        const method = (init?.method ?? 'GET').toUpperCase();
        if (url.endsWith('/api/v1/health')) {
          return new Response(
            JSON.stringify({ status: 'ok', engine: 'xcad', xcfVersion: 1 }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/drawings')) {
          return new Response(
            JSON.stringify([
              {
                docId: v1.docId,
                title: v1.title,
                latestRevId: v1.revId,
                createdAtMs: v1.createdAtMs,
                updatedAtMs: v1.createdAtMs,
                fileSizeBytes: 30_198_989,
              },
            ]),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/drawings/doc-close-8/revisions') && method === 'POST') {
          return new Response(JSON.stringify(v2), {
            status: 201,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        if (url.endsWith('/api/v1/drawings/doc-close-8')) {
          return new Response(JSON.stringify(v1), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        if (url.includes('/revisions') || url.includes('/annotations') || url.includes('/bookmarks')) {
          return new Response(JSON.stringify([]), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        return new Response('Not Found', { status: 404 });
      },
    });

    vi.spyOn(client, 'fetchLayoutXcf').mockImplementation(async (xcfUrl: string) => {
      if (xcfUrl.includes('lay-doc-close-8-v2-model')) {
        v2XcfRequested = true;
        return v2XcfDeferred.promise;
      }
      return new Uint8Array(64).buffer;
    });

    try {
      const wrapper = mount(App, { props: { client }, attachTo: document.body });
      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="btn-layout-switcher"]').exists()).toBe(true);
        expect(wrapper.findAll('[data-testid="loading-indicator"]')).toHaveLength(0);
      });

      // Switch to 图纸库 and trigger version update (leaving v2 XCF fetch in flight)
      await wrapper.get('[data-testid="nav-tab-library"]').trigger('click');
      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="library-more-doc-close-8"]').exists()).toBe(true);
      });

      await wrapper.get('[data-testid="library-more-doc-close-8"]').trigger('click');
      await flushPromises();
      (
        document.body.querySelector(
          '[data-testid="library-update-version-doc-close-8"]',
        ) as HTMLButtonElement
      ).click();
      await flushPromises();

      const inputEl = wrapper.get('[data-testid="upload-dialog-file-input"]')
        .element as HTMLInputElement;
      Object.defineProperty(inputEl, 'files', {
        value: [new File(['0\nSECTION\n0\nEOF\n'], 'xcad-hvac-floorplan-sheet-01-v2.dxf')],
        configurable: true,
      });
      await wrapper.get('[data-testid="upload-dialog-file-input"]').trigger('change');
      await vi.waitFor(() => {
        expect(
          (wrapper.get('[data-testid="btn-confirm-upload"]').element as HTMLButtonElement).disabled,
        ).toBe(false);
      });

      await wrapper.get('[data-testid="btn-confirm-upload"]').trigger('click');
      await vi.waitFor(() => {
        expect(v2XcfRequested).toBe(true);
      });

      // While v2 background refresh is STILL IN FLIGHT, close/clear the last open drawing
      await wrapper.get('[data-testid="library-more-doc-close-8"]').trigger('click');
      await flushPromises();
      (
        document.body.querySelector(
          '[data-testid="library-clear-cache-doc-close-8"]',
        ) as HTMLButtonElement
      ).click();
      await flushPromises();

      // Returning to 审阅台 must show clean empty-prompt with zero stuck loading card
      await wrapper.get('[data-testid="nav-tab-workbench"]').trigger('click');
      await flushPromises();

      expect(wrapper.find('[data-testid="workbench-loading-card"]').exists()).toBe(false);
      expect(wrapper.findAll('[data-testid="loading-indicator"]')).toHaveLength(0);
      expect(wrapper.find('[data-testid="empty-prompt"]').exists()).toBe(true);

      // Resolving the stale in-flight XCF later must NOT resurrect the closed drawing or loading UI
      v2XcfDeferred.resolve(new Uint8Array(64).buffer);
      await flushPromises();
      expect(wrapper.find('[data-testid="workbench-loading-card"]').exists()).toBe(false);
      expect(wrapper.findAll('[data-testid="loading-indicator"]')).toHaveLength(0);
      expect(wrapper.find('[data-testid="empty-prompt"]').exists()).toBe(true);

      wrapper.unmount();
    } finally {
      client.dispose();
      window.history.replaceState({}, '', prevSearch ? `/${prevSearch}` : '/');
    }
  });
});
