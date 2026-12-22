import { flushPromises, mount } from '@vue/test-utils';
import { XCadClient, type DrawingSummaryDto } from '@xcad/sdk';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import App, { resolveInitialActiveView } from './App.vue';
import DisplaySettingsDialog from './components/DisplaySettingsDialog.vue';
import DisplaySettingsPanel from './components/DisplaySettingsPanel.vue';
import DrawingLibraryView from './components/DrawingLibraryView.vue';
import MiddleEllipsisText from './components/MiddleEllipsisText.vue';
import UploadDrawingDialog from './components/UploadDrawingDialog.vue';
import {
  formatDrawingFileSize,
  mergeLibraryDrawings,
  type LibraryDrawingItem,
} from './lib/drawing-library-store';

function makeSummary(index: number, title?: string): DrawingSummaryDto {
  const baseMs = 1_700_000_000_000;
  return {
    docId: `doc-${index}`,
    title: title ?? `sheet-floor-${String(index).padStart(2, '0')}.dwg`,
    latestRevId: `rev-${index}`,
    createdAtMs: baseMs + index * 1000,
    updatedAtMs: baseMs + index * 1000,
  };
}

describe('Phase 2 — Drawing Library Stitch v2.0.0 UX & Default Entry Routing', () => {
  beforeEach(() => {
    localStorage.clear();
  });

  describe('Slice 1: resolveInitialActiveView & default library landing (F1)', () => {
    it('routes standalone / and ?view=library to library, while ?docId=, ?view=workbench, and iframe embeds route to workbench', () => {
      expect(resolveInitialActiveView({ search: '', isEmbeddedFrame: false })).toBe('library');
      expect(resolveInitialActiveView({ search: '?view=library', isEmbeddedFrame: false })).toBe(
        'library',
      );
      expect(
        resolveInitialActiveView({ search: '?view=library', isEmbeddedFrame: true }),
      ).toBe('library');
      expect(resolveInitialActiveView({ search: '?view=workbench', isEmbeddedFrame: false })).toBe(
        'workbench',
      );
      expect(resolveInitialActiveView({ search: '?docId=doc-42', isEmbeddedFrame: false })).toBe(
        'workbench',
      );
      expect(resolveInitialActiveView({ search: '?docId=   ', isEmbeddedFrame: false })).toBe(
        'library',
      );
      expect(
        resolveInitialActiveView({
          search: '?parentOrigin=https://oa.example.com',
          isEmbeddedFrame: false,
        }),
      ).toBe('workbench');
      // Malformed / invalid parentOrigin, invalid view, empty docId, or unknown params in standalone window fall back to library
      expect(
        resolveInitialActiveView({
          search: '?parentOrigin=foo',
          isEmbeddedFrame: false,
        }),
      ).toBe('library');
      expect(
        resolveInitialActiveView({
          search: '?parentOrigin=*',
          isEmbeddedFrame: false,
        }),
      ).toBe('library');
      expect(
        resolveInitialActiveView({
          search: '?parentOrigin=null',
          isEmbeddedFrame: false,
        }),
      ).toBe('library');
      expect(
        resolveInitialActiveView({
          search: '?parentOrigin=javascript:alert(1)',
          isEmbeddedFrame: false,
        }),
      ).toBe('library');
      expect(
        resolveInitialActiveView({
          search: '?view=abc',
          isEmbeddedFrame: false,
        }),
      ).toBe('library');
      expect(
        resolveInitialActiveView({
          search: '?docId=%20&foo=1',
          isEmbeddedFrame: false,
        }),
      ).toBe('library');
      // Invalid view paired with a valid docId ignores invalid view and routes to workbench
      expect(
        resolveInitialActiveView({
          search: '?view=invalid&docId=doc-valid-9',
          isEmbeddedFrame: false,
        }),
      ).toBe('workbench');
      expect(resolveInitialActiveView({ search: '', isEmbeddedFrame: true })).toBe('workbench');
      expect(
        resolveInitialActiveView({
          search: '',
          isEmbeddedFrame: false,
          initialView: 'workbench',
        }),
      ).toBe('workbench');
      expect(
        resolveInitialActiveView({
          search: '?docId=doc-42',
          isEmbeddedFrame: true,
          initialView: 'library',
        }),
      ).toBe('library');
    });

    it('mounts App on standalone / directly in library view and automatically fetches drawings without throwing on minimal mocks', async () => {
      let listCalls = 0;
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
            listCalls += 1;
            return new Response(
              JSON.stringify([makeSummary(1, 'arch-floor-plan.dwg')]),
              { status: 200, headers: { 'Content-Type': 'application/json' } },
            );
          }
          return new Response('Not Found', { status: 404 });
        },
      });

      const wrapper = mount(App, { props: { client } });

      expect(wrapper.find('[data-testid="drawing-library-view"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="left-tool-rail"]').exists()).toBe(false);
      expect(wrapper.get('[data-testid="nav-tab-library"]').attributes('aria-pressed')).toBe(
        'true',
      );

      await new Promise((r) => setTimeout(r, 30));
      expect(listCalls).toBe(1);
      expect(wrapper.find('[data-testid="library-row-doc-1"]').exists()).toBe(true);

      wrapper.unmount();
      client.dispose();

      // Explicit initialView="workbench" skips auto-fetching library and mounts workbench
      let workbenchListCalls = 0;
      const wbClient = new XCadClient({
        baseUrl: 'http://127.0.0.1:8090',
        fetchImpl: async (input) => {
          const url = String(input);
          if (url.endsWith('/api/v1/drawings')) {
            workbenchListCalls += 1;
          }
          return new Response('Not Found', { status: 404 });
        },
      });
      const wbWrapper = mount(App, { props: { client: wbClient, initialView: 'workbench' } });
      expect(wbWrapper.find('[data-testid="drawing-library-view"]').exists()).toBe(false);
      expect(wbWrapper.find('[data-testid="empty-prompt"]').exists()).toBe(true);
      expect(wbWrapper.find('[data-testid="left-tool-rail"]').exists()).toBe(false);
      await new Promise((r) => setTimeout(r, 20));
      expect(workbenchListCalls).toBe(0);
      wbWrapper.unmount();
      wbClient.dispose();

      // Explicit ?view=library&docId=doc-99 stays in library even after async mount settles
      const prevSearch = window.location.search;
      window.history.replaceState({}, '', '/?view=library&docId=doc-99');
      let getDoc99Calls = 0;
      const libPrecedenceClient = new XCadClient({
        baseUrl: 'http://127.0.0.1:8090',
        fetchImpl: async (input) => {
          const url = String(input);
          if (url.endsWith('/api/v1/drawings')) {
            return new Response(JSON.stringify([makeSummary(99, 'sheet-precedence.dwg')]), {
              status: 200,
              headers: { 'Content-Type': 'application/json' },
            });
          }
          if (url.endsWith('/api/v1/drawings/doc-99')) {
            getDoc99Calls += 1;
            return new Response(
              JSON.stringify({
                docId: 'doc-99',
                title: 'sheet-precedence.dwg',
                revId: 'rev-99',
                revNo: 1,
                sourceSha256: 'sha-99',
                sourceFormat: 'dwg',
                status: 'ready',
                createdAtMs: 1_700_000_000_000,
                layouts: [],
              }),
              { status: 200, headers: { 'Content-Type': 'application/json' } },
            );
          }
          return new Response('Not Found', { status: 404 });
        },
      });
      try {
        const libPrecWrapper = mount(App, { props: { client: libPrecedenceClient } });
        await new Promise((r) => setTimeout(r, 30));
        expect(libPrecWrapper.find('[data-testid="drawing-library-view"]').exists()).toBe(true);
        expect(getDoc99Calls).toBe(0);
        libPrecWrapper.unmount();
      } finally {
        libPrecedenceClient.dispose();
        window.history.replaceState({}, '', prevSearch ? `/${prevSearch}` : '/');
      }
    });
  });

  describe('Slice 2: Library Topbar 显示设置 & DisplaySettingsPanel dual mode (F9)', () => {
    it('renames theme section to 外观主题 without subtitle in both full and theme-only modes (and in DisplaySettingsDialog), hides canvas sections in theme-only mode, and layers at z-[35]', () => {
      const baseProps = {
        open: true,
        themePreference: 'dark' as const,
        resolvedTheme: 'dark' as const,
        showLineweight: true,
        wasmHandshake: 'XCF1:v1',
        wasmError: null,
        serverHealth: null,
        serverError: null,
        webglError: null,
        sdkVersion: '0.1.0',
      };

      const fullWrap = mount(DisplaySettingsPanel, {
        props: { ...baseProps, mode: 'full' },
      });
      const fullPanel = fullWrap.get('[data-testid="display-settings-panel"]');
      expect(fullPanel.classes()).toContain('z-[35]');
      expect(fullPanel.text()).toContain('外观主题');
      expect(fullPanel.text()).not.toContain('界面主题');
      expect(fullPanel.text()).not.toContain('画布与界面主题');
      expect(fullPanel.text()).not.toContain('实时切换底色并自动触发 ACI 7 黑白反色');
      expect(fullWrap.find('[data-testid="toggle-lineweight"]').exists()).toBe(true);
      expect(fullWrap.find('[data-testid="diagnostics-disclosure"]').exists()).toBe(false);
      fullWrap.unmount();

      const themeOnlyWrap = mount(DisplaySettingsPanel, {
        props: { ...baseProps, mode: 'theme-only' },
      });
      const themePanel = themeOnlyWrap.get('[data-testid="display-settings-panel"]');
      expect(themePanel.classes()).toContain('z-[35]');
      expect(themePanel.text()).toContain('外观主题');
      expect(themePanel.text()).not.toContain('界面主题');
      expect(themePanel.text()).not.toContain('画布与界面主题');
      expect(themePanel.text()).not.toContain('实时切换底色并自动触发 ACI 7 黑白反色');
      expect(themeOnlyWrap.find('[data-testid="theme-option-dark"]').exists()).toBe(true);
      expect(themeOnlyWrap.find('[data-testid="theme-option-light"]').exists()).toBe(true);
      expect(themeOnlyWrap.find('[data-testid="theme-option-gray"]').exists()).toBe(true);
      expect(themeOnlyWrap.find('[data-testid="theme-option-system"]').exists()).toBe(false);
      expect(themeOnlyWrap.find('[data-testid="toggle-lineweight"]').exists()).toBe(false);
      expect(themeOnlyWrap.find('[data-testid="toggle-watermark"]').exists()).toBe(false);
      expect(themeOnlyWrap.find('[data-testid="diagnostics-disclosure"]').exists()).toBe(false);
      themeOnlyWrap.unmount();

      const dialogWrap = mount(DisplaySettingsDialog, {
        props: baseProps,
      });
      const dialogEl = dialogWrap.get('[data-testid="display-settings-dialog"]');
      expect(dialogEl.text()).toContain('外观主题');
      expect(dialogEl.text()).not.toContain('界面主题');
      dialogWrap.unmount();
    });

    it('exposes 显示设置 in library and empty workbench as theme-only without calling health diagnostics, transitioning to full mode once a drawing is active', async () => {
      let healthCalls = 0;
      const sampleDetail = {
        docId: 'doc-settings-1',
        title: 'settings-sheet.dxf',
        revId: 'rev-1',
        revNo: 1,
        sourceSha256: 'sha-settings-1',
        sourceFormat: 'dxf',
        status: 'ready',
        createdAtMs: 1_700_000_000_000,
        layouts: [
          {
            layoutId: 'lay-settings-model',
            layoutIndex: 0,
            name: 'Model',
            isPaper: false,
            primCount: 12,
            xcfRawLen: 64,
            xcfStoredLen: 64,
            etag: 'e-settings',
            xcfUrl: '/api/v1/drawings/doc-settings-1/layouts/lay-settings-model/xcf',
          },
        ],
      };
      const client = new XCadClient({
        baseUrl: 'http://127.0.0.1:8090',
        fetchImpl: async (input, init) => {
          const url = String(input);
          if (url.endsWith('/api/v1/health')) {
            healthCalls += 1;
            return new Response(
              JSON.stringify({ status: 'ok', engine: 'xcad', xcfVersion: 1 }),
              { status: 200, headers: { 'Content-Type': 'application/json' } },
            );
          }
          if (url.endsWith('/api/v1/drawings') && init?.method === 'POST') {
            return new Response(JSON.stringify(sampleDetail), {
              status: 201,
              headers: { 'Content-Type': 'application/json' },
            });
          }
          if (url.endsWith('/api/v1/drawings')) {
            return new Response(JSON.stringify([]), {
              status: 200,
              headers: { 'Content-Type': 'application/json' },
            });
          }
          if (url.includes('/xcf')) {
            return new Response(new Uint8Array(64), { status: 200 });
          }
          return new Response('Not Found', { status: 404 });
        },
      });

      const wrapper = mount(App, { props: { client }, attachTo: document.body });
      try {
        await vi.waitFor(() => {
          expect(healthCalls).toBeGreaterThanOrEqual(1);
        });
        const healthCallsAfterMount = healthCalls;

        // Topbar right zone renders btn-add-drawing, btn-display-settings (设置), reviewer-identity-capsule in order
        const settingsBtn = wrapper.get('[data-testid="btn-display-settings"]');
        expect(settingsBtn.text()).toContain('设置');
        expect(settingsBtn.attributes('title')).toBeUndefined();
        expect(settingsBtn.attributes('aria-label')).toBe('设置');
        expect(settingsBtn.attributes('aria-expanded')).toBe('false');

        // Click 设置 in library -> opens theme-only panel without calling refreshDiagnostics
        await settingsBtn.trigger('click');
        expect(settingsBtn.attributes('aria-expanded')).toBe('true');
        expect(wrapper.find('[data-testid="display-settings-panel"]').exists()).toBe(true);
        expect(wrapper.find('[data-testid="theme-option-dark"]').exists()).toBe(true);
        expect(wrapper.find('[data-testid="theme-option-light"]').exists()).toBe(true);
        expect(wrapper.find('[data-testid="theme-option-gray"]').exists()).toBe(true);
        expect(wrapper.find('[data-testid="theme-option-system"]').exists()).toBe(false);
        expect(wrapper.find('[data-testid="toggle-lineweight"]').exists()).toBe(false);
        expect(wrapper.find('[data-testid="toggle-show-text"]').exists()).toBe(false);
        expect(wrapper.find('[data-testid="toggle-show-minimap"]').exists()).toBe(false);
        expect(wrapper.find('[data-testid="toggle-show-ucs-icon"]').exists()).toBe(false);
        expect(wrapper.find('[data-testid="view-rotation-0"]').exists()).toBe(false);
        expect(wrapper.find('[data-testid="toggle-watermark"]').exists()).toBe(false);
        expect(wrapper.find('[data-testid="diagnostics-disclosure"]').exists()).toBe(false);
        await flushPromises();
        expect(healthCalls).toBe(healthCallsAfterMount);

        // Escape closes DisplaySettingsPanel in library view
        window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
        await flushPromises();
        expect(wrapper.find('[data-testid="display-settings-panel"]').exists()).toBe(false);

        // Re-open in library, then switch to empty workbench -> panel auto-closes on view transition
        await settingsBtn.trigger('click');
        expect(wrapper.find('[data-testid="display-settings-panel"]').exists()).toBe(true);
        await wrapper.get('[data-testid="nav-tab-workbench"]').trigger('click');
        expect(wrapper.find('[data-testid="display-settings-panel"]').exists()).toBe(false);

        // Open in empty workbench (no active drawing) -> MUST match library theme-only panel and NOT call health diagnostics
        await wrapper.get('[data-testid="btn-display-settings"]').trigger('click');
        expect(wrapper.find('[data-testid="display-settings-panel"]').exists()).toBe(true);
        expect(wrapper.find('[data-testid="theme-option-dark"]').exists()).toBe(true);
        expect(wrapper.find('[data-testid="theme-option-light"]').exists()).toBe(true);
        expect(wrapper.find('[data-testid="theme-option-gray"]').exists()).toBe(true);
        expect(wrapper.find('[data-testid="theme-option-system"]').exists()).toBe(false);
        expect(wrapper.find('[data-testid="toggle-lineweight"]').exists()).toBe(false);
        expect(wrapper.find('[data-testid="toggle-show-text"]').exists()).toBe(false);
        expect(wrapper.find('[data-testid="toggle-show-minimap"]').exists()).toBe(false);
        expect(wrapper.find('[data-testid="toggle-show-ucs-icon"]').exists()).toBe(false);
        expect(wrapper.find('[data-testid="view-rotation-0"]').exists()).toBe(false);
        expect(wrapper.find('[data-testid="toggle-watermark"]').exists()).toBe(false);
        expect(wrapper.find('[data-testid="diagnostics-disclosure"]').exists()).toBe(false);
        await flushPromises();
        expect(healthCalls).toBe(healthCallsAfterMount);

        // Load a drawing while DisplaySettingsPanel is already open -> transitions seamlessly to full mode and refreshes diagnostics once
        const inputEl = wrapper.get('[data-testid="file-input"]').element as HTMLInputElement;
        Object.defineProperty(inputEl, 'files', {
          value: [new File(['0\nSECTION\n0\nEOF\n'], 'settings-sheet.dxf')],
          configurable: true,
        });
        await wrapper.get('[data-testid="file-input"]').trigger('change');
        await vi.waitFor(() => {
          expect(wrapper.find('[data-testid="toggle-lineweight"]').exists()).toBe(true);
          expect(wrapper.find('[data-testid="toggle-show-text"]').exists()).toBe(true);
          expect(wrapper.find('[data-testid="toggle-show-minimap"]').exists()).toBe(true);
          expect(wrapper.find('[data-testid="toggle-show-ucs-icon"]').exists()).toBe(true);
          expect(wrapper.find('[data-testid="view-rotation-0"]').exists()).toBe(true);
          expect(wrapper.find('[data-testid="toggle-watermark"]').exists()).toBe(true);
          expect(wrapper.find('[data-testid="diagnostics-disclosure"]').exists()).toBe(false);
          expect(healthCalls).toBe(healthCallsAfterMount + 1);
        });
        expect(wrapper.get('[data-testid="display-settings-panel"]').text()).toContain('外观主题');
        expect(wrapper.get('[data-testid="display-settings-panel"]').text()).not.toContain('界面主题');
        expect(wrapper.get('[data-testid="display-settings-panel"]').text()).not.toContain(
          '实时切换底色',
        );

        // Close and reopen in loaded workbench -> remains full mode and refreshes diagnostics exactly once more
        await wrapper.get('[data-testid="btn-display-settings"]').trigger('click');
        expect(wrapper.find('[data-testid="display-settings-panel"]').exists()).toBe(false);
        await wrapper.get('[data-testid="btn-display-settings"]').trigger('click');
        await vi.waitFor(() => {
          expect(wrapper.find('[data-testid="toggle-lineweight"]').exists()).toBe(true);
          expect(wrapper.find('[data-testid="diagnostics-disclosure"]').exists()).toBe(false);
          expect(healthCalls).toBe(healthCallsAfterMount + 2);
        });
      } finally {
        wrapper.unmount();
        client.dispose();
      }
    });
  });

  describe('Slice 3: Shared MiddleEllipsisText component (F7)', () => {
    it('splits long filenames (> 22 chars) preserving 10-char tail, descender clearance, zero native title, and truncation-only Tooltip', async () => {
      const longName = '示例园区一号楼北翼首层总图校审参考文件_复核版_A-102.dwg';
      const wrapper = mount(MiddleEllipsisText, {
        props: {
          text: longName,
          focusable: true,
        },
        attrs: {
          'data-testid': 'middle-ellipsis-sample',
        },
        attachTo: document.body,
      });

      const root = wrapper.get('[data-testid="middle-ellipsis-sample"]');
      expect(root.text()).toBe(longName);
      expect(root.attributes('title')).toBeUndefined();
      expect(root.attributes('tabindex')).toBe('0');

      const spans = root.findAll('span');
      expect(spans).toHaveLength(2);
      expect(spans[0]!.classes()).toContain('truncate');
      expect(spans[0]!.classes()).toContain('min-w-0');
      expect(spans[0]!.classes()).toContain('leading-[20px]');
      expect(spans[1]!.classes()).toContain('shrink-0');
      expect(spans[1]!.classes()).toContain('leading-[20px]');
      expect(spans[1]!.classes()).toContain('pr-px');
      expect(spans[1]!.text()).toBe('_A-102.dwg');

      // Not truncated yet -> no tooltip
      await root.trigger('focus');
      await flushPromises();
      expect(wrapper.find('[role="tooltip"]').exists()).toBe(false);

      // Simulate overflow on head span -> tooltip enabled on focus
      const headEl = spans[0]!.element as HTMLElement;
      Object.defineProperty(headEl, 'clientWidth', { value: 90, configurable: true });
      Object.defineProperty(headEl, 'scrollWidth', { value: 300, configurable: true });
      window.dispatchEvent(new Event('resize'));
      await flushPromises();

      await root.trigger('blur');
      await root.trigger('focus');
      await vi.waitFor(() => {
        const tooltip = wrapper.find('[role="tooltip"]');
        expect(tooltip.exists()).toBe(true);
        expect(tooltip.text()).toContain(longName);
      });

      // Short filename -> single span with pr-px & leading-[20px]
      await wrapper.setProps({ text: 'arch-ground.dwg', focusable: false });
      const shortRoot = wrapper.get('[data-testid="middle-ellipsis-sample"]');
      expect(shortRoot.attributes('tabindex')).toBeUndefined();
      const shortSpans = shortRoot.findAll('span');
      expect(shortSpans).toHaveLength(1);
      expect(shortSpans[0]!.classes()).toContain('leading-[20px]');
      expect(shortSpans[0]!.classes()).toContain('pr-px');

      wrapper.unmount();
    });
  });

  describe('Slice 4: DrawingLibraryView toolbar, honest columns, actions, and ⋯ 清空审阅缓存 (F2/F4/F5/F6/F7/F10/F11/F12/F14)', () => {
    function makeLibraryItems(): LibraryDrawingItem[] {
      return [
        {
          docId: 'doc-active',
          title: '示例园区一号楼北翼首层总图校审参考文件_复核版_sheet-a1.dwg',
          latestRevId: 'rev-1',
          revNo: 3,
          createdAtMs: 1_700_000_000_000,
          updatedAtMs: 1_700_000_100_000,
          fileSizeBytes: Math.round(5.12 * 1024 * 1024),
          layoutCount: 2,
          thumbnailDataUrl: 'data:image/png;base64,AAA',
          annotationCount: 5,
          missingImages: [],
          isInSession: true,
          isActive: true,
        },
        {
          docId: 'doc-session',
          title: 'struct-beam-detail.dwg',
          latestRevId: 'rev-2',
          revNo: 2,
          createdAtMs: 1_700_000_000_000,
          updatedAtMs: 1_700_000_050_000,
          fileSizeBytes: 764 * 1024,
          layoutCount: 1,
          thumbnailDataUrl: 'data:image/png;base64,BBB',
          annotationCount: 1,
          missingImages: [],
          isInSession: true,
          isActive: false,
        },
        {
          docId: 'doc-cloud',
          title: 'hvac-duct-layout.dwg',
          latestRevId: 'rev-3',
          revNo: null,
          createdAtMs: 1_700_000_000_000,
          updatedAtMs: 1_700_000_000_000,
          fileSizeBytes: null,
          layoutCount: null,
          thumbnailDataUrl: null,
          annotationCount: null,
          missingImages: [],
          isInSession: false,
          isActive: false,
        },
      ];
    }

    it('renders single-row compact toolbar without visible duplicate h1 or 待实现 clutter, pure-neutral tablist with keyboard nav, object-contain thumbnails, honest 6-column list, and 继续审阅 / 打开审阅', async () => {
      const wrapper = mount(DrawingLibraryView, {
        props: { items: makeLibraryItems(), loading: false, loadError: null },
        attachTo: document.body,
      });

      // Zero "待实现" strings anywhere in DOM
      expect(wrapper.html()).not.toContain('待实现');

      // Duplicate visible h1 removed (sr-only only) and dead status filter strip removed
      const h1 = wrapper.find('h1');
      if (h1.exists()) {
        expect(h1.classes()).toContain('sr-only');
      }
      expect(wrapper.find('[data-testid="library-filter-annotating"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="library-filter-pending"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="library-filter-approved"]').exists()).toBe(false);

      // Search input widened to w-80 with visible keyboard focus ring (no focus:outline-none)
      const searchInput = wrapper.get('[data-testid="library-search-input"]');
      expect(searchInput.classes()).toContain('focus-visible:outline-focus-ring');
      expect(searchInput.classes()).not.toContain('focus:outline-none');

      // Pure-neutral Grid | List tablist with keyboard navigation (ArrowRight/ArrowLeft/Home/End)
      const gridTab = wrapper.get('[data-testid="library-view-grid"]');
      const listTab = wrapper.get('[data-testid="library-view-list"]');
      expect(gridTab.attributes('role')).toBe('tab');
      expect(gridTab.attributes('aria-selected')).toBe('true');
      expect(gridTab.classes().join(' ')).toContain('bg-surface-container');
      expect(gridTab.classes().join(' ')).not.toContain('bg-focus-accent-surface');

      // Grid cards: no naked ×, no disabled trash/more, no 云端 badge on unopened card, object-contain thumbnail
      expect(wrapper.find('[data-testid^="library-close-"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid^="library-delete-disabled-"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid^="library-more-disabled-"]').exists()).toBe(false);
      expect(wrapper.get('[data-testid="library-row-doc-cloud"]').text()).not.toContain('云端');
      const cardImg = wrapper.get('[data-testid="library-row-doc-active"] img');
      expect(cardImg.classes()).toContain('object-contain');
      expect(cardImg.classes()).not.toContain('object-cover');

      // Primary action semantics: active shows 继续审阅, others show 打开审阅
      expect(wrapper.get('[data-testid="library-open-doc-active"]').text()).toBe('继续审阅');
      expect(wrapper.get('[data-testid="library-open-doc-session"]').text()).toBe('打开审阅');
      expect(wrapper.get('[data-testid="library-open-doc-cloud"]').text()).toBe('打开审阅');

      // ⋯ menu rendered uniformly on ALL records (both isInSession and cloud) for laser alignment
      expect(wrapper.find('[data-testid="library-more-doc-active"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="library-more-doc-session"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="library-more-doc-cloud"]').exists()).toBe(true);
      expect(
        wrapper.get('[data-testid="library-more-doc-active"]').attributes('data-in-session'),
      ).toBe('true');
      expect(
        wrapper.get('[data-testid="library-more-doc-cloud"]').attributes('data-in-session'),
      ).toBe('false');

      // Grid card file sizes render inline on title row when known and omit blank placeholder when null
      const activeSizeEl = wrapper.get('[data-testid="library-size-doc-active"]');
      expect(activeSizeEl.text().trim()).toBe('5.12 MB');
      expect(activeSizeEl.classes()).toContain('font-sans');
      expect(activeSizeEl.classes()).toContain('tabular-nums');
      expect(wrapper.get('[data-testid="library-size-doc-session"]').text().trim()).toBe('764 KB');
      expect(wrapper.find('[data-testid="library-size-doc-cloud"]').exists()).toBe(false);

      // MiddleEllipsisText applied on long filename in Grid card (no native title)
      const activeRow = wrapper.get('[data-testid="library-row-doc-active"]');
      expect(activeRow.find('[title]').exists()).toBe(false);

      // ArrowRight on Grid tab switches to List view and focuses List tab
      (gridTab.element as HTMLElement).focus();
      await gridTab.trigger('keydown', { key: 'ArrowRight' });
      expect(wrapper.find('[data-testid="library-list-view"]').exists()).toBe(true);
      expect(document.activeElement).toBe(listTab.element);

      // List view has exact 7 honest columns: 图纸名称 | 图纸大小 | 版本 | 布局数 | 批注数 | 更新时间 | 操作
      const headers = wrapper.findAll('thead th').map((th) => th.text().trim());
      expect(headers).toEqual(['图纸名称', '图纸大小', '版本', '布局数', '批注数', '更新时间', '操作']);
      expect(wrapper.get('[data-testid="library-size-doc-active"]').text().trim()).toBe('5.12 MB');
      expect(wrapper.get('[data-testid="library-size-doc-active"]').classes()).toContain('font-sans');
      expect(wrapper.get('[data-testid="library-size-doc-active"]').classes()).toContain('tabular-nums');
      expect(wrapper.get('[data-testid="library-size-doc-session"]').text().trim()).toBe('764 KB');
      expect(wrapper.get('[data-testid="library-size-doc-cloud"]').text().trim()).toBe('—');

      // List view also renders ⋯ uniformly on ALL rows (including cloud-only doc-cloud)
      expect(wrapper.find('[data-testid="library-more-doc-active"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="library-more-doc-session"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="library-more-doc-cloud"]').exists()).toBe(true);

      // List thumbnail uses object-contain and clicking list title opens drawing
      const listImg = wrapper.get('[data-testid="library-row-doc-active"] img');
      expect(listImg.classes()).toContain('object-contain');
      await wrapper.get('[data-testid="library-list-open-doc-cloud"]').trigger('click');
      expect(wrapper.emitted('openDrawing')?.[0]?.[0]).toMatchObject({ docId: 'doc-cloud' });

      // Empty state CTA unified to 添加图纸
      await wrapper.setProps({ items: [] });
      expect(wrapper.get('[data-testid="library-empty-open-btn"]').text()).toContain('添加图纸');

      wrapper.unmount();
    });

    it('clears cache immediately via ⋯ -> 清空审阅缓存 when no unsaved state exists, and requires Dialog confirmation when docId is in unsavedDocIds', async () => {
      const wrapper = mount(DrawingLibraryView, {
        props: {
          items: makeLibraryItems(),
          loading: false,
          loadError: null,
          unsavedDocIds: new Set(['doc-active']),
        },
        attachTo: document.body,
      });

      // 1. doc-session has NO unsaved state -> ⋯ menu order is 清空审阅缓存 -> 更新版本 -> separator -> 删除图纸
      await wrapper.get('[data-testid="library-more-doc-session"]').trigger('click');
      await flushPromises();
      const sessionMenu = document.body.querySelector('[role="menu"]') as HTMLElement | null;
      expect(sessionMenu).not.toBeNull();
      const sessionMenuChildren = Array.from(sessionMenu!.children).map((el) =>
        el.getAttribute('role') === 'separator' ? '---' : (el.getAttribute('data-testid') ?? ''),
      );
      expect(sessionMenuChildren).toEqual([
        'library-clear-cache-doc-session',
        'library-update-version-doc-session',
        '---',
        'library-delete-drawing-doc-session',
      ]);
      const clearSessionBtn = document.body.querySelector(
        '[data-testid="library-clear-cache-doc-session"]',
      ) as HTMLButtonElement | null;
      const deleteSessionBtn = document.body.querySelector(
        '[data-testid="library-delete-drawing-doc-session"]',
      ) as HTMLButtonElement | null;
      expect(clearSessionBtn).not.toBeNull();
      expect(deleteSessionBtn).not.toBeNull();
      expect(clearSessionBtn!.textContent).toContain('清空审阅缓存');
      expect(deleteSessionBtn!.textContent).toContain('删除图纸');
      expect(deleteSessionBtn!.className).toContain('text-status-danger');
      // Distinct icons between 清空审阅缓存 (RiEraserLine) and 删除图纸 (RiDeleteBinLine)
      expect(clearSessionBtn!.querySelector('svg path')?.getAttribute('d')).not.toBe(
        deleteSessionBtn!.querySelector('svg path')?.getAttribute('d'),
      );
      clearSessionBtn!.click();
      await flushPromises();

      expect(wrapper.emitted('closeDrawing')?.[0]).toEqual(['doc-session']);
      expect(
        wrapper.find('[data-testid="library-clear-cache-confirm-dialog"][open]').exists(),
      ).toBe(false);

      // 2. doc-active HAS unsaved state -> opens confirmation Dialog, cancelling emits nothing, confirming emits closeDrawing
      await wrapper.get('[data-testid="library-more-doc-active"]').trigger('click');
      await flushPromises();
      const clearActiveBtn = document.body.querySelector(
        '[data-testid="library-clear-cache-doc-active"]',
      ) as HTMLButtonElement | null;
      expect(clearActiveBtn).not.toBeNull();
      clearActiveBtn!.click();
      await flushPromises();

      expect(wrapper.emitted('closeDrawing')).toHaveLength(1);
      expect(
        wrapper.find('[data-testid="library-clear-cache-confirm-dialog"][open]').exists(),
      ).toBe(true);

      await wrapper.get('[data-testid="library-clear-cache-confirm-btn"]').trigger('click');
      await flushPromises();
      expect(wrapper.emitted('closeDrawing')?.[1]).toEqual(['doc-active']);
      expect(
        wrapper.find('[data-testid="library-clear-cache-confirm-dialog"][open]').exists(),
      ).toBe(false);

      // 3. doc-cloud (isInSession === false) opens ⋯ menu with exact order: 更新版本 -> separator -> 删除图纸 (zero 暂无可执行操作, zero clear-cache)
      await wrapper.get('[data-testid="library-more-doc-cloud"]').trigger('click');
      await flushPromises();
      let cloudMenu: HTMLElement | null = null;
      await vi.waitFor(() => {
        cloudMenu = document.body.querySelector(
          '[role="menu"][aria-label*="hvac-duct-layout.dwg"]',
        ) as HTMLElement | null;
        expect(cloudMenu).not.toBeNull();
      });
      const cloudMenuChildren = Array.from(cloudMenu!.children).map((el) =>
        el.getAttribute('role') === 'separator' ? '---' : (el.getAttribute('data-testid') ?? ''),
      );
      expect(cloudMenuChildren).toEqual([
        'library-update-version-doc-cloud',
        '---',
        'library-delete-drawing-doc-cloud',
      ]);
      expect(cloudMenu!.textContent).not.toContain('暂无可执行操作');
      expect(cloudMenu!.textContent).not.toContain('待实现');
      expect(
        document.body.querySelector('[data-testid="library-clear-cache-doc-cloud"]'),
      ).toBeNull();
      expect(
        document.body.querySelector('[data-testid="library-more-empty-doc-cloud"]'),
      ).toBeNull();

      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
      await flushPromises();
      await vi.waitFor(() => {
        expect(
          document.body.querySelector('[data-testid="library-update-version-doc-cloud"]'),
        ).toBeNull();
      });

      wrapper.unmount();
    });
  });

  describe('Slice 5: Stitch Upward Page-Size Popover Listbox & Windowed Pagination Nav (F3/F8)', () => {
    function makeManyItems(count: number): LibraryDrawingItem[] {
      return Array.from({ length: count }, (_, idx) => ({
        docId: `doc-${idx + 1}`,
        title: `sheet-plan-${String(idx + 1).padStart(3, '0')}.dwg`,
        latestRevId: `rev-${idx + 1}`,
        revNo: 1,
        createdAtMs: 1_700_000_000_000 - idx * 60_000,
        updatedAtMs: 1_700_000_000_000 - idx * 60_000,
        fileSizeBytes: (idx + 1) * 1024 * 64,
        layoutCount: 1,
        thumbnailDataUrl: null,
        annotationCount: 0,
        missingImages: [],
        isInSession: false,
        isActive: false,
      }));
    }

    it('replaces native select with body-portaled upward role="listbox" (12/20/50/100), full keyboard navigation, localStorage persistence, and windowed <nav aria-label="图纸分页导航">', async () => {
      const wrapper = mount(DrawingLibraryView, {
        props: { items: makeManyItems(90), loading: false, loadError: null },
        attachTo: document.body,
      });

      // Zero native <select> elements
      expect(wrapper.find('select').exists()).toBe(false);

      // Left summary + trigger
      const countSummary = wrapper.get('[data-testid="library-total-count"]');
      expect(countSummary.attributes('aria-live')).toBe('polite');
      expect(countSummary.text()).toContain('共 90 份图纸');

      const trigger = wrapper.get('[data-testid="library-page-size-trigger"]');
      expect(trigger.attributes('aria-haspopup')).toBe('listbox');
      expect(trigger.attributes('aria-expanded')).toBe('false');
      expect(trigger.text()).toContain('12 条/页');

      // Right <nav aria-label="图纸分页导航"> with 上一页, windowed page buttons (90 / 12 = 8 pages), 下一页
      const nav = wrapper.get('nav[aria-label="图纸分页导航"]');
      expect(nav.get('[data-testid="library-page-prev"]').text()).toContain('上一页');
      expect(nav.get('[data-testid="library-page-next"]').text()).toContain('下一页');
      const page1Btn = nav.get('[data-testid="library-page-btn-1"]');
      expect(page1Btn.attributes('aria-current')).toBe('page');
      expect(page1Btn.classes()).toContain('bg-surface-container');
      expect(page1Btn.classes()).toContain('border-outline');
      expect(nav.find('[data-testid="library-page-btn-8"]').exists()).toBe(true);

      // Click page 3 directly
      await nav.get('[data-testid="library-page-btn-3"]').trigger('click');
      expect(nav.get('[data-testid="library-page-btn-3"]').attributes('aria-current')).toBe('page');
      expect(wrapper.get('[data-testid="library-page-indicator"]').text()).toContain('3 / 8');

      // Open custom upward listbox via click (FIRST open: focus MUST automatically move to active option without manual .focus())
      (trigger.element as HTMLElement).focus();
      await trigger.trigger('click');
      await flushPromises();
      expect(trigger.attributes('aria-expanded')).toBe('true');

      let options: HTMLElement[] = [];
      await vi.waitFor(() => {
        const listbox = document.body.querySelector('[role="listbox"]') as HTMLElement | null;
        expect(listbox).not.toBeNull();
        options = Array.from(listbox!.querySelectorAll('[role="option"]')) as HTMLElement[];
        expect(options).toHaveLength(4);
        expect(document.activeElement).toBe(options[0]);
      });
      expect(options.map((el) => el.textContent?.trim())).toEqual([
        '12 条/页',
        '20 条/页',
        '50 条/页',
        '100 条/页',
      ]);
      expect(options[0]!.getAttribute('aria-selected')).toBe('true');

      // Keyboard navigation directly from document.activeElement: ArrowDown -> 20, ArrowDown -> 50, Enter -> selects 50 & persists
      document.activeElement!.dispatchEvent(
        new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true }),
      );
      await flushPromises();
      expect(document.activeElement).toBe(options[1]);

      document.activeElement!.dispatchEvent(
        new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true }),
      );
      await flushPromises();
      expect(document.activeElement).toBe(options[2]);

      document.activeElement!.dispatchEvent(
        new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }),
      );
      await flushPromises();

      expect(trigger.attributes('aria-expanded')).toBe('false');
      expect(trigger.text()).toContain('50 条/页');
      expect(localStorage.getItem('xcad-library-page-size')).toBe('50');
      expect(wrapper.findAll('[data-testid^="library-row-"]')).toHaveLength(50);
      expect(wrapper.get('[data-testid="library-page-indicator"]').text()).toContain('1 / 2');

      // Open via ArrowDown on trigger -> automatically focuses currently selected option (50), End -> 100, Home -> 12, Escape -> closes without changing value
      (trigger.element as HTMLElement).focus();
      await trigger.trigger('keydown', { key: 'ArrowDown' });
      await flushPromises();
      let reopenedOpts: HTMLElement[] = [];
      await vi.waitFor(() => {
        reopenedOpts = Array.from(
          document.body.querySelectorAll('[role="listbox"] [role="option"]'),
        ) as HTMLElement[];
        expect(reopenedOpts).toHaveLength(4);
        expect(document.activeElement).toBe(reopenedOpts[2]);
      });
      document.activeElement!.dispatchEvent(
        new KeyboardEvent('keydown', { key: 'End', bubbles: true }),
      );
      await flushPromises();
      expect(document.activeElement).toBe(reopenedOpts[3]);

      document.activeElement!.dispatchEvent(
        new KeyboardEvent('keydown', { key: 'Home', bubbles: true }),
      );
      await flushPromises();
      expect(document.activeElement).toBe(reopenedOpts[0]);

      document.activeElement!.dispatchEvent(
        new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }),
      );
      await flushPromises();
      expect(trigger.attributes('aria-expanded')).toBe('false');
      expect(trigger.text()).toContain('50 条/页');

      wrapper.unmount();
    });
  });

  describe('Slice 6: Library file drop -> UploadDrawingDialog staged auto-upload & rollback (F13)', () => {
    it('opens UploadDrawingDialog on DrawingLibraryView drop, auto-uploads in staged isolation without jumping to workbench, and rolls back on cancel', async () => {
      let uploadPosts = 0;
      const deletedDocIds: string[] = [];
      const droppedDetail = {
        docId: 'doc-dropped-staged',
        title: 'dropped-library-sheet.dxf',
        revId: 'rev-dropped-1',
        revNo: 1,
        sourceSha256: 'sha-dropped',
        sourceFormat: 'dxf',
        status: 'ready',
        createdAtMs: 1_700_000_000_000,
        layouts: [],
      };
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
            uploadPosts += 1;
            return new Response(JSON.stringify(droppedDetail), {
              status: 201,
              headers: { 'Content-Type': 'application/json' },
            });
          }
          if (url.endsWith('/api/v1/drawings/doc-dropped-staged') && init?.method === 'DELETE') {
            deletedDocIds.push('doc-dropped-staged');
            return new Response(null, { status: 204 });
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

      const wrapper = mount(App, { props: { client }, attachTo: document.body });
      await flushPromises();

      expect(wrapper.find('[data-testid="drawing-library-view"]').exists()).toBe(true);

      const droppedDxf = new File(['0\nSECTION\n0\nEOF\n'], 'dropped-library-sheet.dxf', {
        type: 'application/dxf',
      });
      const dropEvent = new Event('drop', { bubbles: true, cancelable: true });
      Object.defineProperty(dropEvent, 'dataTransfer', {
        value: { files: [droppedDxf] },
      });
      wrapper.element.dispatchEvent(dropEvent);

      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="upload-drawing-dialog"][open]').exists()).toBe(true);
        expect(wrapper.get('[data-testid="upload-file-queue"]').text()).toContain(
          'dropped-library-sheet.dxf',
        );
        expect(wrapper.get('[data-testid="upload-file-queue"]').text()).toContain('解析完成');
      });

      // Staged auto-upload runs inside dialog without polluting library rows or force-jumping to workbench
      expect(uploadPosts).toBe(1);
      expect(wrapper.find('[data-testid="drawing-library-view"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="library-row-doc-dropped-staged"]').exists()).toBe(false);

      // Clicking 取消 rolls back staged docId via DELETE and closes modal
      await wrapper.get('[data-testid="btn-cancel-upload"]').trigger('click');
      await vi.waitFor(() => {
        expect(deletedDocIds).toEqual(['doc-dropped-staged']);
        expect(wrapper.find('[data-testid="upload-drawing-dialog"][open]').exists()).toBe(false);
      });

      wrapper.unmount();
      client.dispose();
    });
  });

  describe('Slice 7: Empty workbench chrome shielding, cold-load 404 zero-flash, and last-drawing cleanup', () => {
    it('shields left rail, bottom telemetry, topbar drawing tools, canvas context menu, and workbench shortcuts when workbench has no active drawing (keeping Escape for DisplaySettingsPanel)', async () => {
      const client = new XCadClient({
        baseUrl: 'http://127.0.0.1:8090',
        fetchImpl: async () => new Response('Not Found', { status: 404 }),
      });

      const wrapper = mount(App, {
        props: { client, initialView: 'workbench' },
        attachTo: document.body,
      });
      await flushPromises();

      // Empty workbench hides drawing-dependent chrome
      expect(wrapper.find('[data-testid="empty-prompt"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="left-tool-rail"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="coord-readout"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="btn-layer-manager"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="btn-compare-drawings"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="btn-export-print"]').exists()).toBe(false);

      // Keeps 显示设置 + 审图员 in topbar right zone
      expect(wrapper.find('[data-testid="btn-display-settings"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="reviewer-identity-capsule"]').exists()).toBe(true);

      // Blocks canvas right-click context menu when no drawing is active
      await wrapper.get('[data-testid="cad-canvas"]').trigger('contextmenu', {
        clientX: 200,
        clientY: 180,
      });
      expect(wrapper.find('[data-testid="canvas-context-menu"]').exists()).toBe(false);

      // Shields workbench shortcuts (l, m, a, b, z, f, F3, Ctrl+P, Ctrl+F)
      for (const key of ['l', 'm', 'a', 'b', 'z', 'f', 'F3']) {
        const ev = new KeyboardEvent('keydown', { key, cancelable: true });
        window.dispatchEvent(ev);
        expect(ev.defaultPrevented).toBe(false);
      }
      const ctrlP = new KeyboardEvent('keydown', { key: 'p', ctrlKey: true, cancelable: true });
      window.dispatchEvent(ctrlP);
      expect(ctrlP.defaultPrevented).toBe(false);
      const ctrlF = new KeyboardEvent('keydown', { key: 'f', ctrlKey: true, cancelable: true });
      window.dispatchEvent(ctrlF);
      expect(ctrlF.defaultPrevented).toBe(false);

      expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="text-search-panel"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="print-export-dialog"][open]').exists()).toBe(false);

      // Escape still closes theme-only DisplaySettingsPanel cleanly in empty workbench
      await wrapper.get('[data-testid="btn-display-settings"]').trigger('click');
      expect(wrapper.find('[data-testid="display-settings-panel"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="theme-option-dark"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="theme-option-light"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="theme-option-gray"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="theme-option-system"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="toggle-lineweight"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="toggle-show-text"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="toggle-show-minimap"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="toggle-show-ucs-icon"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="view-rotation-0"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="toggle-watermark"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="diagnostics-disclosure"]').exists()).toBe(false);
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', cancelable: true }));
      await flushPromises();
      expect(wrapper.find('[data-testid="display-settings-panel"]').exists()).toBe(false);

      wrapper.unmount();
      client.dispose();
    });

    it('shows centered cold-load indicator with zero toolbar flash during ?docId=missing-404 and recovers cleanly with error-banner + empty-prompt', async () => {
      const prevSearch = window.location.search;
      window.history.replaceState({}, '', '/?docId=missing-404');

      let resolve404!: (res: Response) => void;
      const pending404 = new Promise<Response>((res) => {
        resolve404 = res;
      });

      const client = new XCadClient({
        baseUrl: 'http://127.0.0.1:8090',
        fetchImpl: async (input) => {
          const url = String(input);
          if (url.endsWith('/api/v1/drawings/missing-404')) {
            return pending404;
          }
          return new Response('Not Found', { status: 404 });
        },
      });

      try {
        const wrapper = mount(App, { props: { client }, attachTo: document.body });
        await flushPromises();

        // While cold-loading: centered loading-indicator (count === 1), NO empty-prompt, NO left rail / bottom bar / layer btn
        expect(wrapper.findAll('[data-testid="loading-indicator"]')).toHaveLength(1);
        expect(wrapper.get('[data-testid="loading-indicator"]').text()).toContain('正在加载图纸');
        expect(wrapper.find('[data-testid="empty-prompt"]').exists()).toBe(false);
        expect(wrapper.find('[data-testid="left-tool-rail"]').exists()).toBe(false);
        expect(wrapper.find('[data-testid="btn-layer-manager"]').exists()).toBe(false);

        // Resolve with 404 -> loading clears, error-banner + empty-prompt show, still zero workbench chrome
        resolve404(
          new Response(JSON.stringify({ error: 'Drawing not found' }), {
            status: 404,
            headers: { 'Content-Type': 'application/json' },
          }),
        );
        await vi.waitFor(() => {
          expect(wrapper.findAll('[data-testid="loading-indicator"]')).toHaveLength(0);
          expect(wrapper.find('[data-testid="error-banner"]').exists()).toBe(true);
          expect(wrapper.find('[data-testid="empty-prompt"]').exists()).toBe(true);
        });
        expect(wrapper.find('[data-testid="left-tool-rail"]').exists()).toBe(false);
        expect(wrapper.find('[data-testid="btn-layer-manager"]').exists()).toBe(false);

        wrapper.unmount();
      } finally {
        client.dispose();
        window.history.replaceState({}, '', prevSearch ? `/${prevSearch}` : '/');
      }
    });

    it('clears all floating panels and modes when closing the last open drawing so returning to workbench shows pure empty state', async () => {
      const sampleDetail = {
        docId: 'doc-last',
        title: 'sole-sheet.dxf',
        revId: 'rev-1',
        revNo: 1,
        sourceSha256: 'sha-last',
        sourceFormat: 'dxf',
        status: 'ready',
        createdAtMs: 1_700_000_000_000,
        layouts: [
          {
            layoutId: 'lay-last-model',
            layoutIndex: 0,
            name: 'Model',
            isPaper: false,
            primCount: 10,
            xcfRawLen: 64,
            xcfStoredLen: 64,
            etag: 'e-last',
            xcfUrl: '/api/v1/drawings/doc-last/layouts/lay-last-model/xcf',
          },
        ],
      };

      const client = new XCadClient({
        baseUrl: 'http://127.0.0.1:8090',
        fetchImpl: async (input, init) => {
          const url = String(input);
          if (url.endsWith('/api/v1/drawings') && init?.method === 'POST') {
            return new Response(JSON.stringify(sampleDetail), {
              status: 201,
              headers: { 'Content-Type': 'application/json' },
            });
          }
          if (url.endsWith('/api/v1/drawings')) {
            return new Response(JSON.stringify([makeSummary(1, 'sole-sheet.dxf')]).replace('doc-1', 'doc-last'), {
              status: 200,
              headers: { 'Content-Type': 'application/json' },
            });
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

      // Upload sole drawing -> full workbench chrome appears
      const inputEl = wrapper.get('[data-testid="file-input"]').element as HTMLInputElement;
      Object.defineProperty(inputEl, 'files', {
        value: [new File(['0\nEOF\n'], 'sole-sheet.dxf')],
        configurable: true,
      });
      await wrapper.get('[data-testid="file-input"]').trigger('change');
      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="left-tool-rail"]').exists()).toBe(true);
        expect(wrapper.find('[data-testid="btn-layer-manager"]').exists()).toBe(true);
      });

      // Open LayerPanel and switch to 图纸库, then clear cache for sole drawing
      await wrapper.get('[data-testid="btn-layer-manager"]').trigger('click');
      expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(true);
      await wrapper.get('[data-testid="nav-tab-library"]').trigger('click');
      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="library-more-doc-last"]').exists()).toBe(true);
      });
      expect(wrapper.find('[data-testid="workbench-ready-dot"]').exists()).toBe(true);

      await wrapper.get('[data-testid="library-more-doc-last"]').trigger('click');
      let clearBtn: HTMLButtonElement | null = null;
      await vi.waitFor(() => {
        clearBtn = document.body.querySelector(
          '[data-testid="library-clear-cache-doc-last"]',
        ) as HTMLButtonElement | null;
        expect(clearBtn).not.toBeNull();
      });
      clearBtn!.click();
      await flushPromises();

      // Ready dot disappears; returning to 审阅台 shows pure empty state with ZERO residual panels and theme-only DisplaySettingsPanel
      expect(wrapper.find('[data-testid="workbench-ready-dot"]').exists()).toBe(false);
      await wrapper.get('[data-testid="nav-tab-workbench"]').trigger('click');
      expect(wrapper.find('[data-testid="empty-prompt"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="layer-panel"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="left-tool-rail"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="btn-layer-manager"]').exists()).toBe(false);

      await wrapper.get('[data-testid="btn-display-settings"]').trigger('click');
      expect(wrapper.find('[data-testid="display-settings-panel"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="theme-option-gray"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="toggle-lineweight"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="diagnostics-disclosure"]').exists()).toBe(false);

      wrapper.unmount();
      client.dispose();
    });
  });

  describe('Slice 8: Unified empty-prompt (+ 添加图纸) & Stitch v2 确认 unconditionally lands in 图纸库', () => {
    it('shows 添加 DWG、DXF、DWS 或 DWT 图纸开始审阅 + 添加图纸 CTA, auto-uploads in UploadDrawingDialog, and clicking 确认 unconditionally lands in 图纸库', async () => {
      let uploaded = false;
      const uploadedDetail = {
        docId: 'doc-uploaded-wb',
        title: 'wb-upload-sheet.dxf',
        revId: 'rev-1',
        revNo: 1,
        sourceSha256: 'sha-wb',
        sourceFormat: 'dxf',
        status: 'ready',
        createdAtMs: 1_700_000_000_000,
        layouts: [
          {
            layoutId: 'lay-wb-model',
            layoutIndex: 0,
            name: 'Model',
            isPaper: false,
            primCount: 15,
            xcfRawLen: 64,
            xcfStoredLen: 64,
            etag: 'e-wb',
            xcfUrl: '/api/v1/drawings/doc-uploaded-wb/layouts/lay-wb-model/xcf',
          },
        ],
      };

      const client = new XCadClient({
        baseUrl: 'http://127.0.0.1:8090',
        fetchImpl: async (input, init) => {
          const url = String(input);
          if (url.endsWith('/api/v1/drawings') && init?.method === 'POST') {
            uploaded = true;
            return new Response(JSON.stringify(uploadedDetail), {
              status: 201,
              headers: { 'Content-Type': 'application/json' },
            });
          }
          if (url.endsWith('/api/v1/drawings')) {
            const list = uploaded
              ? [
                  {
                    docId: 'doc-uploaded-wb',
                    title: 'wb-upload-sheet.dxf',
                    latestRevId: 'rev-1',
                    createdAtMs: 1_700_000_000_000,
                    updatedAtMs: 1_700_000_000_000,
                  },
                ]
              : [];
            return new Response(JSON.stringify(list), {
              status: 200,
              headers: { 'Content-Type': 'application/json' },
            });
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

      const emptyPrompt = wrapper.get('[data-testid="empty-prompt"]');
      expect(emptyPrompt.text()).toContain('添加 DWG、DXF、DWS 或 DWT 图纸开始审阅');
      const openBtn = wrapper.get('[data-testid="empty-open-btn"]');
      expect(openBtn.text()).toContain('添加图纸');
      expect(wrapper.get('[data-testid="empty-library-btn"]').text()).toContain('前往图纸库');

      // Clicking 添加图纸 opens UploadDrawingDialog
      await openBtn.trigger('click');
      expect(wrapper.find('[data-testid="upload-drawing-dialog"][open]').exists()).toBe(true);

      // Selecting a DXF file auto-uploads immediately and enables 确认
      const dialogInput = wrapper.get('[data-testid="upload-dialog-file-input"]')
        .element as HTMLInputElement;
      Object.defineProperty(dialogInput, 'files', {
        value: [new File(['0\nSECTION\n0\nEOF\n'], 'wb-upload-sheet.dxf')],
        configurable: true,
      });
      await wrapper.get('[data-testid="upload-dialog-file-input"]').trigger('change');
      await vi.waitFor(() => {
        expect(wrapper.get('[data-testid="upload-file-queue"]').text()).toContain('解析完成');
        expect(
          (wrapper.get('[data-testid="btn-confirm-upload"]').element as HTMLButtonElement).disabled,
        ).toBe(false);
      });

      // Zero legacy post-upload swap buttons
      expect(wrapper.find('[data-testid="btn-go-library"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="btn-open-first-uploaded"]').exists()).toBe(false);

      // Clicking 确认 unconditionally closes dialog and switches to 图纸库 showing the committed drawing!
      await wrapper.get('[data-testid="btn-confirm-upload"]').trigger('click');
      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="upload-drawing-dialog"][open]').exists()).toBe(false);
        expect(wrapper.find('[data-testid="drawing-library-view"]').exists()).toBe(true);
        expect(wrapper.find('[data-testid="library-row-doc-uploaded-wb"]').exists()).toBe(true);
      });

      wrapper.unmount();
      client.dispose();
    });
  });

  describe('Slice 9: File Size Formatting, Update Version Modal & Rollback, and Delete Drawing Confirmation', () => {
    it('formats file sizes accurately across B / KB / MB / GB and invalid/null values', () => {
      expect(formatDrawingFileSize(null)).toBe('—');
      expect(formatDrawingFileSize(undefined)).toBe('—');
      expect(formatDrawingFileSize(0)).toBe('—');
      expect(formatDrawingFileSize(-128)).toBe('—');
      expect(formatDrawingFileSize(Number.NaN)).toBe('—');
      expect(formatDrawingFileSize(Number.POSITIVE_INFINITY)).toBe('—');
      expect(formatDrawingFileSize(512)).toBe('512 B');
      expect(formatDrawingFileSize(1024)).toBe('1.0 KB');
      expect(formatDrawingFileSize(9.5 * 1024)).toBe('9.5 KB');
      expect(formatDrawingFileSize(10 * 1024)).toBe('10 KB');
      expect(formatDrawingFileSize(764 * 1024)).toBe('764 KB');
      expect(formatDrawingFileSize(Math.round(5.12 * 1024 * 1024))).toBe('5.12 MB');
      expect(formatDrawingFileSize(Math.round(50.3 * 1024 * 1024))).toBe('50.3 MB');
      expect(formatDrawingFileSize(Math.round(1.25 * 1024 ** 3))).toBe('1.25 GB');

      const merged = mergeLibraryDrawings({
        serverSummaries: [
          { ...makeSummary(1, 'sized-server.dwg'), fileSizeBytes: 512_000 },
          { ...makeSummary(2, 'unsized-server.dwg'), fileSizeBytes: null },
        ],
        sessionDrawings: [
          {
            docId: 'doc-2',
            title: 'unsized-server.dwg',
            revId: 'rev-2',
            revNo: 2,
            sourceSha256: 'sha-2',
            sourceFormat: 'dwg',
            status: 'ready',
            createdAtMs: 1_700_000_002_000,
            layouts: [],
            fileSizeBytes: 2_097_152,
          },
        ],
        activeDocId: null,
      });
      expect(merged.find((item) => item.docId === 'doc-1')?.fileSizeBytes).toBe(512_000);
      expect(merged.find((item) => item.docId === 'doc-2')?.fileSizeBytes).toBe(2_097_152);
    });

    it('supports update-version mode in UploadDrawingDialog: single CAD replacement rolls back prior staged revision, cancel rolls back via discardStagedRevision (never discardStagedDrawing), and confirm commits', async () => {
      let uploadCount = 0;
      const uploadFile = vi.fn(async (file: File) => {
        uploadCount += 1;
        return {
          docId: 'doc-target-1',
          title: 'arch-main.dwg',
          revId: `rev-staged-${uploadCount}`,
          revNo: uploadCount + 1,
          sourceSha256: `sha-v${uploadCount + 1}`,
          sourceFormat: 'dxf',
          status: 'ready',
          createdAtMs: 1_700_000_100_000 + uploadCount * 1000,
          layouts: [],
          fileSizeBytes: file.size,
        };
      });
      const discardStagedDrawing = vi.fn(async () => {});
      const discardStagedRevision = vi.fn(async () => {});

      const wrapper = mount(UploadDrawingDialog, {
        props: {
          open: true,
          uploadFile,
          discardStagedDrawing,
          discardStagedRevision,
          targetDrawing: {
            docId: 'doc-target-1',
            title: 'arch-main.dwg',
            revNo: 1,
          },
        },
      });

      expect(wrapper.get('#upload-drawing-dialog-title').text()).toBe('更新图纸版本');
      const targetInfo = wrapper.get('[data-testid="upload-target-drawing-info"]');
      expect(targetInfo.text()).toContain('目标图纸：');
      expect(targetInfo.text()).toContain('arch-main.dwg');
      expect(targetInfo.text()).toContain('V1');
      expect(wrapper.get('[data-testid="btn-confirm-upload"]').text().trim()).toBe('确认更新');

      // Select first candidate revision -> uploads rev-staged-1
      const fileInput = wrapper.get('[data-testid="upload-dialog-file-input"]');
      const revFile1 = new File(['0\nSECTION\n0\nEOF\n'], 'arch-main-v2.dxf', {
        type: 'application/dxf',
      });
      Object.defineProperty(fileInput.element, 'files', { value: [revFile1], configurable: true });
      await fileInput.trigger('change');
      await vi.waitFor(() => {
        expect(uploadFile).toHaveBeenCalledTimes(1);
        expect(wrapper.get('[data-testid="upload-file-queue"]').text()).toContain('解析完成');
      });

      // Replace with another main CAD before confirming -> rolls back rev-staged-1 via discardStagedRevision, uploads rev-staged-2
      const revFile2 = new File(['0\nSECTION\n0\nEOF\n'], 'arch-main-v2-fixed.dxf', {
        type: 'application/dxf',
      });
      Object.defineProperty(fileInput.element, 'files', { value: [revFile2], configurable: true });
      await fileInput.trigger('change');
      await vi.waitFor(() => {
        expect(discardStagedRevision).toHaveBeenCalledWith('doc-target-1', 'rev-staged-1');
        expect(uploadFile).toHaveBeenCalledTimes(2);
        expect(wrapper.get('[data-testid="upload-file-queue"]').text()).toContain(
          'arch-main-v2-fixed.dxf',
        );
        expect(wrapper.get('[data-testid="upload-file-queue"]').text()).not.toContain(
          'arch-main-v2.dxf',
        );
      });
      expect(discardStagedDrawing).not.toHaveBeenCalled();

      // Cancel rolls back rev-staged-2 via discardStagedRevision (NEVER discardStagedDrawing)
      await wrapper.get('[data-testid="btn-cancel-upload"]').trigger('click');
      expect(discardStagedRevision).toHaveBeenCalledWith('doc-target-1', 'rev-staged-2');
      expect(discardStagedDrawing).not.toHaveBeenCalled();

      // Reopen, upload rev-staged-3, and click 确认更新 -> emits confirm and does NOT rollback rev-staged-3
      await wrapper.setProps({ open: false });
      await wrapper.setProps({ open: true });
      const revFile3 = new File(['0\nSECTION\n0\nEOF\n'], 'arch-main-v3.dxf', {
        type: 'application/dxf',
      });
      Object.defineProperty(fileInput.element, 'files', { value: [revFile3], configurable: true });
      await fileInput.trigger('change');
      await vi.waitFor(() => {
        expect(uploadFile).toHaveBeenCalledTimes(3);
        expect(
          (wrapper.get('[data-testid="btn-confirm-upload"]').element as HTMLButtonElement).disabled,
        ).toBe(false);
      });
      await wrapper.get('[data-testid="btn-confirm-upload"]').trigger('click');
      expect(wrapper.emitted('confirm')?.[0]?.[0]).toEqual([
        {
          detail: expect.objectContaining({ docId: 'doc-target-1', revId: 'rev-staged-3', revNo: 4 }),
          thumbnailDataUrl: null,
        },
      ]);
      expect(discardStagedRevision).toHaveBeenCalledTimes(2);
      expect(discardStagedDrawing).not.toHaveBeenCalled();

      wrapper.unmount();
    });

    it('runs DrawingLibraryView delete confirmation with pending state, error preservation, and success callback in both grid and list views', async () => {
      let rejectFirst!: (err: Error) => void;
      let resolveSecond!: () => void;
      const deleteDrawing = vi
        .fn<(docId: string) => Promise<void>>()
        .mockImplementationOnce(
          () =>
            new Promise<void>((_res, rej) => {
              rejectFirst = rej;
            }),
        )
        .mockImplementationOnce(
          () =>
            new Promise<void>((res) => {
              resolveSecond = res;
            }),
        );

      const items: LibraryDrawingItem[] = [
        {
          docId: 'doc-del-1',
          title: 'active-delete-target.dwg',
          latestRevId: 'rev-1',
          revNo: 2,
          createdAtMs: 1_700_000_000_000,
          updatedAtMs: 1_700_000_000_000,
          fileSizeBytes: 1_500_000,
          layoutCount: 1,
          thumbnailDataUrl: null,
          annotationCount: 2,
          missingImages: [],
          isInSession: true,
          isActive: true,
        },
      ];

      const wrapper = mount(DrawingLibraryView, {
        props: { items, loading: false, loadError: null, deleteDrawing },
        attachTo: document.body,
      });

      // Open ⋯ -> 删除图纸 -> opens confirm dialog with permanent deletion + active review warning
      await wrapper.get('[data-testid="library-more-doc-del-1"]').trigger('click');
      await flushPromises();
      const delMenuBtn = document.body.querySelector(
        '[data-testid="library-delete-drawing-doc-del-1"]',
      ) as HTMLButtonElement;
      delMenuBtn.click();
      await flushPromises();

      const dialog = wrapper.get('[data-testid="library-delete-drawing-confirm-dialog"]');
      expect(dialog.attributes('open')).toBeDefined();
      expect(dialog.text()).toContain('active-delete-target.dwg');
      expect(dialog.text()).toContain('不可恢复');
      expect(dialog.text()).toContain('当前审阅');

      // Click 确认删除 -> pending state shows 删除中… and disables buttons
      await wrapper.get('[data-testid="library-delete-drawing-confirm-btn"]').trigger('click');
      expect(deleteDrawing).toHaveBeenCalledWith('doc-del-1');
      expect(wrapper.get('[data-testid="library-delete-drawing-confirm-btn"]').text()).toContain(
        '删除中…',
      );
      expect(
        (
          wrapper.get('[data-testid="library-delete-drawing-confirm-btn"]')
            .element as HTMLButtonElement
        ).disabled,
      ).toBe(true);

      // Server error keeps dialog open and renders inline error message
      rejectFirst(new Error('HTTP 500 服务端删除失败'));
      await vi.waitFor(() => {
        expect(wrapper.get('[data-testid="library-delete-drawing-error"]').text()).toContain(
          'HTTP 500 服务端删除失败',
        );
      });
      expect(dialog.attributes('open')).toBeDefined();

      // Retry succeeds -> closes dialog cleanly
      await wrapper.get('[data-testid="library-delete-drawing-confirm-btn"]').trigger('click');
      resolveSecond();
      await vi.waitFor(() => {
        expect(dialog.attributes('open')).toBeUndefined();
      });

      wrapper.unmount();
    });

    it('integrates App.vue update-version (deferred thumbnail upload, cancel rollback, active workbench refresh) and delete-drawing end-to-end', async () => {
      const deletedRevisions: Array<{ docId: string; revId: string }> = [];
      const deletedDrawings: string[] = [];
      const fetchedXcfUrls: string[] = [];
      let revCounter = 1;
      let serverSummaries = [
        {
          docId: 'doc-e2e-1',
          title: 'building-plan.dxf',
          latestRevId: 'rev-1',
          createdAtMs: 1_700_000_000_000,
          updatedAtMs: 1_700_000_000_000,
          fileSizeBytes: 524_288,
        },
      ];

      const makeRevDetail = (revNo: number, fileSizeBytes: number) => ({
        docId: 'doc-e2e-1',
        title: 'building-plan.dxf',
        revId: `rev-${revNo}`,
        revNo,
        sourceSha256: `sha-rev-${revNo}`,
        sourceFormat: 'dxf',
        status: 'ready',
        createdAtMs: 1_700_000_000_000 + revNo * 5000,
        fileSizeBytes,
        layouts: [
          {
            layoutId: `lay-rev-${revNo}-model`,
            layoutIndex: 0,
            name: 'Model',
            isPaper: false,
            primCount: 20 + revNo,
            xcfRawLen: 64,
            xcfStoredLen: 64,
            etag: `etag-${revNo}`,
            xcfUrl: `/api/v1/drawings/doc-e2e-1/layouts/lay-rev-${revNo}-model/xcf`,
          },
        ],
      });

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
          if (url.endsWith('/api/v1/drawings') && (!init?.method || init.method === 'GET')) {
            return new Response(JSON.stringify(serverSummaries), {
              status: 200,
              headers: { 'Content-Type': 'application/json' },
            });
          }
          if (url.endsWith('/api/v1/drawings/doc-e2e-1') && (!init?.method || init.method === 'GET')) {
            return new Response(JSON.stringify(makeRevDetail(1, 524_288)), {
              status: 200,
              headers: { 'Content-Type': 'application/json' },
            });
          }
          if (url.endsWith('/api/v1/drawings/doc-e2e-1/revisions') && init?.method === 'POST') {
            revCounter += 1;
            const detail = makeRevDetail(revCounter, 2_097_152);
            return new Response(JSON.stringify(detail), {
              status: 201,
              headers: { 'Content-Type': 'application/json' },
            });
          }
          if (url.endsWith('/api/v1/drawings/doc-e2e-1/revisions') && (!init?.method || init.method === 'GET')) {
            return new Response(JSON.stringify([]), {
              status: 200,
              headers: { 'Content-Type': 'application/json' },
            });
          }
          const delRevMatch = url.match(/\/api\/v1\/drawings\/([^/]+)\/revisions\/([^/]+)$/);
          if (delRevMatch && init?.method === 'DELETE') {
            deletedRevisions.push({
              docId: decodeURIComponent(delRevMatch[1]!),
              revId: decodeURIComponent(delRevMatch[2]!),
            });
            return new Response(null, { status: 204 });
          }
          if (url.endsWith('/api/v1/drawings/doc-e2e-1') && init?.method === 'DELETE') {
            deletedDrawings.push('doc-e2e-1');
            serverSummaries = [];
            return new Response(null, { status: 204 });
          }
          if (url.includes('/annotations') || url.includes('/bookmarks')) {
            return new Response(JSON.stringify([]), {
              status: 200,
              headers: { 'Content-Type': 'application/json' },
            });
          }
          if (url.includes('/xcf')) {
            fetchedXcfUrls.push(url);
            return new Response(new Uint8Array(64), { status: 200 });
          }
          return new Response('Not Found', { status: 404 });
        },
      });

      const wrapper = mount(App, { props: { client }, attachTo: document.body });
      try {
        await vi.waitFor(() => {
          expect(wrapper.find('[data-testid="library-row-doc-e2e-1"]').exists()).toBe(true);
        });
        expect(wrapper.get('[data-testid="library-size-doc-e2e-1"]').text().trim()).toBe('512 KB');

        // Open drawing into workbench so it becomes 当前审阅 (V1)
        await wrapper.get('[data-testid="library-open-doc-e2e-1"]').trigger('click');
        await vi.waitFor(() => {
          expect(wrapper.get('[data-testid="active-drawing-title"]').text()).toBe(
            'building-plan.dxf',
          );
        });

        // Return to 图纸库, click ⋯ -> 更新版本
        await wrapper.get('[data-testid="nav-tab-library"]').trigger('click');
        await vi.waitFor(() => {
          expect(wrapper.find('[data-testid="library-more-doc-e2e-1"]').exists()).toBe(true);
        });
        await wrapper.get('[data-testid="library-more-doc-e2e-1"]').trigger('click');
        await flushPromises();
        (
          document.body.querySelector(
            '[data-testid="library-update-version-doc-e2e-1"]',
          ) as HTMLButtonElement
        ).click();
        await flushPromises();

        expect(wrapper.get('#upload-drawing-dialog-title').text()).toBe('更新图纸版本');

        // Upload rev-2 then cancel -> calls deleteRevision('doc-e2e-1', 'rev-2')
        const inputEl = wrapper.get('[data-testid="upload-dialog-file-input"]')
          .element as HTMLInputElement;
        Object.defineProperty(inputEl, 'files', {
          value: [new File(['0\nSECTION\n0\nEOF\n'], 'building-plan-v2.dxf')],
          configurable: true,
        });
        await wrapper.get('[data-testid="upload-dialog-file-input"]').trigger('change');
        await vi.waitFor(() => {
          expect(wrapper.get('[data-testid="upload-file-queue"]').text()).toContain('解析完成');
        });
        await wrapper.get('[data-testid="btn-cancel-upload"]').trigger('click');
        await vi.waitFor(() => {
          expect(deletedRevisions).toEqual([{ docId: 'doc-e2e-1', revId: 'rev-2' }]);
        });

        // Re-open 更新版本, upload rev-3, confirm -> updates summary + reloads active workbench layout to rev-3
        await wrapper.get('[data-testid="library-more-doc-e2e-1"]').trigger('click');
        await flushPromises();
        (
          document.body.querySelector(
            '[data-testid="library-update-version-doc-e2e-1"]',
          ) as HTMLButtonElement
        ).click();
        await flushPromises();

        const v3File = new File(['0\nSECTION\n0\nEOF\n'], 'building-plan-v3.dxf');
        Object.defineProperty(inputEl, 'files', { value: [v3File], configurable: true });
        await wrapper.get('[data-testid="upload-dialog-file-input"]').trigger('change');
        await vi.waitFor(() => {
          expect(
            (wrapper.get('[data-testid="btn-confirm-upload"]').element as HTMLButtonElement)
              .disabled,
          ).toBe(false);
        });
        // Update server summary stub to reflect rev-3 for subsequent refresh
        serverSummaries = [
          {
            docId: 'doc-e2e-1',
            title: 'building-plan.dxf',
            latestRevId: 'rev-3',
            createdAtMs: 1_700_000_000_000,
            updatedAtMs: 1_700_000_015_000,
            fileSizeBytes: 2_097_152,
          },
        ];
        await wrapper.get('[data-testid="btn-confirm-upload"]').trigger('click');

        await vi.waitFor(() => {
          expect(wrapper.get('[data-testid="library-size-doc-e2e-1"]').text().trim()).toBe('2.00 MB');
          expect(wrapper.get('[data-testid="library-row-doc-e2e-1"]').text()).toContain('V3');
          expect(fetchedXcfUrls.some((u) => u.includes('lay-rev-3-model'))).toBe(true);
        });

        // Delete active drawing via ⋯ -> 删除图纸 -> 确认删除
        await wrapper.get('[data-testid="library-more-doc-e2e-1"]').trigger('click');
        await flushPromises();
        (
          document.body.querySelector(
            '[data-testid="library-delete-drawing-doc-e2e-1"]',
          ) as HTMLButtonElement
        ).click();
        await flushPromises();
        await wrapper.get('[data-testid="library-delete-drawing-confirm-btn"]').trigger('click');

        await vi.waitFor(() => {
          expect(deletedDrawings).toEqual(['doc-e2e-1']);
          expect(wrapper.find('[data-testid="library-row-doc-e2e-1"]').exists()).toBe(false);
          expect(wrapper.find('[data-testid="workbench-ready-dot"]').exists()).toBe(false);
        });
      } finally {
        wrapper.unmount();
        client.dispose();
      }
    });

    it('isolates historical session revision fileSizeBytes from newer summary.latestRevId metadata', () => {
      const merged = mergeLibraryDrawings({
        serverSummaries: [
          {
            docId: 'doc-hist',
            title: 'plan.dxf',
            latestRevId: 'rev-2',
            createdAtMs: 1_000,
            updatedAtMs: 2_000,
            fileSizeBytes: 5_242_880,
          },
        ],
        sessionDrawings: [
          {
            docId: 'doc-hist',
            title: 'plan.dxf',
            revId: 'rev-1',
            revNo: 1,
            sourceSha256: 'sha1',
            sourceFormat: 'dxf',
            status: 'ready',
            createdAtMs: 1_000,
            layouts: [],
            fileSizeBytes: 1_048_576,
          } as never,
        ],
        activeDocId: 'doc-hist',
        getFileSizeBytes: () => 9_999_999,
      });
      expect(merged[0]?.revNo).toBe(1);
      expect(merged[0]?.fileSizeBytes).toBe(1_048_576);

      const unknownHist = mergeLibraryDrawings({
        serverSummaries: [
          {
            docId: 'doc-hist-unknown',
            title: 'legacy.dxf',
            latestRevId: 'rev-2',
            createdAtMs: 1_000,
            updatedAtMs: 2_000,
            fileSizeBytes: 5_242_880,
          },
        ],
        sessionDrawings: [
          {
            docId: 'doc-hist-unknown',
            title: 'legacy.dxf',
            revId: 'rev-1',
            revNo: 1,
            sourceSha256: 'sha1',
            sourceFormat: 'dxf',
            status: 'ready',
            createdAtMs: 1_000,
            layouts: [],
          },
        ],
        activeDocId: 'doc-hist-unknown',
        getFileSizeBytes: () => 5_242_880,
      });
      expect(unknownHist[0]?.fileSizeBytes).toBeNull();
    });
  });
});
