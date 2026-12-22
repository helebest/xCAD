import { mount } from '@vue/test-utils';
import {
  CadCamera,
  XCadClient,
  type DrawingDetailDto,
  type TextSearchMatch,
  type TileStreamProgress,
} from '@xcad/sdk';
import { describe, expect, it, vi } from 'vitest';
import App from './App.vue';
import DrawingTabStrip from './components/DrawingTabStrip.vue';
import DisplaySettingsDialog from './components/DisplaySettingsDialog.vue';
import GridOverviewPanel, { type GridOverviewItem } from './components/GridOverviewPanel.vue';
import MinimapOverlay from './components/MinimapOverlay.vue';
import TextSearchPanel from './components/TextSearchPanel.vue';
import {
  chunkCompanionImageUploads,
  partitionUploadFiles,
  partitionUploadFilesWithSniff,
} from './file-grouping';
import { projectCharBoxParallelogram } from './search-highlight';

function makeDoc(
  docId: string,
  title: string,
  overrides: Partial<DrawingDetailDto> = {},
): DrawingDetailDto {
  return {
    docId,
    title,
    revId: `rev-${docId}`,
    revNo: 1,
    sourceSha256: 'abc',
    sourceFormat: 'dxf',
    status: 'ready',
    createdAtMs: 1,
    layouts: [
      {
        layoutId: `${docId}-model`,
        layoutIndex: 0,
        name: 'Model',
        isPaper: false,
        primCount: 10,
        xcfRawLen: 64,
        xcfStoredLen: 64,
        etag: 'e1',
        xcfUrl: `/api/v1/drawings/${docId}/layouts/${docId}-model/xcf`,
      },
    ],
    ...overrides,
  };
}

describe('M2d file grouping & DrawingTabStrip (B-01)', () => {
  it('partitions multi-file uploads into CAD drawings and companion raster images', () => {
    const files = [
      new File(['dxf1'], 'plan_a.dxf'),
      new File(['png1'], 'SiteMap.PNG'),
      new File(['dwg1'], 'plan_b.DWG'),
      new File(['jpg1'], 'photo.jpeg'),
      new File(['bmp1'], 'scan.bmp'),
      new File(['gif1'], 'overlay.gif'),
      new File(['raw'], 'disguised.cad'),
    ];

    const grouped = partitionUploadFiles(files);
    expect(grouped.cadFiles.map((f) => f.name)).toEqual([
      'plan_a.dxf',
      'plan_b.DWG',
      'disguised.cad',
    ]);
    expect(grouped.rasterFiles.map((f) => f.name)).toEqual([
      'SiteMap.PNG',
      'photo.jpeg',
      'scan.bmp',
      'overlay.gif',
    ]);
  });

  it('sniffs raster magic bytes so disguised DXF named .png routes as CAD, and chunks >64 companion rasters without truncation', async () => {
    const pngMagic = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0]);
    const disguisedDxf = new File(['0\r\nSECTION\r\n2\r\nENTITIES\r\n0\r\nEOF\r\n'], 'wrong.png');
    const genuinePng = new File([pngMagic], 'real_bg.png');

    const sniffed = await partitionUploadFilesWithSniff([disguisedDxf, genuinePng]);
    expect(sniffed.cadFiles.map((f) => f.name)).toEqual(['wrong.png']);
    expect(sniffed.rasterFiles.map((f) => f.name)).toEqual(['real_bg.png']);

    const manyImages = Array.from({ length: 130 }, (_, i) => new File([pngMagic], `img_${i}.png`));
    const chunks = chunkCompanionImageUploads(manyImages);
    expect(chunks.map((c) => c.length)).toEqual([64, 64, 2]);
  });

  it('renders scrollable tab strip with selection, close action, tile micro-progress, and missing-images button', async () => {
    const docs = [
      makeDoc('doc-1', 'floor_plan_01.dxf', { missingImages: ['site.png', 'detail.jpg'] }),
      makeDoc('doc-2', 'elevation_02.dwg'),
    ];
    const tileProgress: TileStreamProgress = {
      totalTiles: 16,
      mountedTiles: 5,
      inFlightTiles: 2,
      pendingTiles: 9,
    };

    const wrapper = mount(DrawingTabStrip, {
      props: {
        drawings: docs,
        activeDocId: 'doc-1',
        tileProgress,
      },
    });

    expect(wrapper.get('[data-testid="tab-scroll-left"]').attributes('aria-label')).toBeTruthy();
    expect(wrapper.get('[data-testid="tab-scroll-right"]').attributes('aria-label')).toBeTruthy();

    const tab1 = wrapper.get('[data-testid="doc-tab-doc-1"]');
    expect(tab1.attributes('role')).toBe('tab');
    expect(tab1.attributes('aria-selected')).toBe('true');
    expect(wrapper.get('[data-testid="tab-tile-progress"]').text()).toContain('5/16');

    await wrapper.get('[data-testid="doc-tab-doc-2"]').trigger('click');
    expect(wrapper.emitted('select')?.[0]?.[0]).toEqual(docs[1]);

    await wrapper.get('[data-testid="doc-tab-close-doc-2"]').trigger('click');
    expect(wrapper.emitted('close')?.[0]).toEqual(['doc-2']);

    const missingBtn = wrapper.get('[data-testid="missing-images-btn-doc-1"]');
    expect(missingBtn.text()).toContain('2');
    await missingBtn.trigger('click');
    expect(wrapper.emitted('uploadMissingImages')?.[0]).toEqual(['doc-1']);

    wrapper.unmount();
  });
});

describe('M2d GridOverviewPanel (B-02) & DisplaySettingsDialog (B-07/B-10)', () => {
  it('renders adaptive grid overview items using 2D snapshots (zero extra WebGL2 contexts) and emits select on click', async () => {
    const items: GridOverviewItem[] = [
      {
        sceneKey: 'doc-1:lay-1',
        docId: 'doc-1',
        layoutId: 'lay-1',
        title: 'plan_a.dxf',
        layoutName: 'Model',
        primCount: 120,
        isActive: true,
        thumbnailUrl: null,
      },
      {
        sceneKey: 'doc-2:lay-2',
        docId: 'doc-2',
        layoutId: 'lay-2',
        title: 'plan_b.dxf',
        layoutName: 'Layout1',
        primCount: 45,
        isActive: false,
        thumbnailUrl: null,
      },
    ];

    const wrapper = mount(GridOverviewPanel, {
      props: {
        open: true,
        items,
      },
    });

    expect(wrapper.find('[data-testid="grid-overview-panel"]').exists()).toBe(true);
    const cards = wrapper.findAll('[data-testid^="grid-card-"]');
    expect(cards.length).toBe(2);
    expect(cards[0]!.text()).toContain('plan_a.dxf');
    expect(cards[1]!.text()).toContain('Layout1');

    await wrapper.get('[data-testid="grid-card-doc-2:lay-2"]').trigger('click');
    expect(wrapper.emitted('select')?.[0]?.[0]).toEqual(items[1]);

    wrapper.unmount();
  });

  it('exposes eye-care gray theme, lineweight scale input/change, showText switch, and showMinimap switch in DisplaySettingsDialog', async () => {
    const wrapper = mount(DisplaySettingsDialog, {
      props: {
        open: true,
        themePreference: 'dark',
        resolvedTheme: 'dark',
        showLineweight: true,
        lineweightScale: 1.0,
        showText: true,
        showMinimap: true,
        wasmHandshake: 'XCF1:v1',
        wasmError: null,
        serverHealth: { status: 'ok', engine: 'xcad', xcfVersion: 1 },
        serverError: null,
        webglError: null,
        sdkVersion: '0.1.0',
      },
    });

    // Gray theme option
    const grayBtn = wrapper.get('[data-testid="theme-option-gray"]');
    expect(grayBtn.text()).toContain('护眼灰');
    await grayBtn.trigger('click');
    expect(wrapper.emitted('update:themePreference')?.[0]).toEqual(['gray']);

    // Lineweight scale slider: @input -> update:lineweightScale, @change -> commitLineweightScale
    expect(wrapper.get('[data-testid="lineweight-scale-readout"]').text()).toBe('1.0x');
    const slider = wrapper.get('[data-testid="lineweight-scale-slider"]');
    await slider.setValue('2.2');
    await slider.trigger('input');
    await slider.trigger('change');
    expect(wrapper.emitted('update:lineweightScale')?.at(-1)).toEqual([2.2]);
    expect(wrapper.emitted('commitLineweightScale')?.length).toBeGreaterThanOrEqual(1);

    // Show text toggle
    const textSwitch = wrapper.get('[data-testid="toggle-show-text"]');
    await textSwitch.setValue(false);
    expect(wrapper.emitted('update:showText')?.[0]).toEqual([false]);

    // Show minimap toggle
    const minimapSwitch = wrapper.get('[data-testid="toggle-show-minimap"]');
    await minimapSwitch.setValue(false);
    expect(wrapper.emitted('update:showMinimap')?.[0]).toEqual([false]);

    wrapper.unmount();
  });
});

describe('M2d MinimapOverlay (B-11) & TextSearchPanel (B-12)', () => {
  it('projects minimap click & pointer-drag to world coordinates and emits navigate', async () => {
    const wrapper = mount(MinimapOverlay, {
      props: {
        visible: true,
        thumbnailUrl: null,
        sceneExtents: [0, 0, 200, 150],
        cameraViewBounds: [50, 40, 150, 110],
        theme: 'dark',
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

    // Click center of minimap -> world center (100, 75)
    await canvas.trigger('pointerdown', { clientX: 196, clientY: 172, pointerId: 1, button: 0 });
    const firstEmit = wrapper.emitted('navigate')?.[0] as [number, number] | undefined;
    expect(firstEmit).toBeDefined();
    expect(firstEmit![0]).toBeCloseTo(100, 0);
    expect(firstEmit![1]).toBeCloseTo(75, 0);

    // Drag right-up -> world X increases, world Y increases
    await canvas.trigger('pointermove', { clientX: 240, clientY: 140, pointerId: 1 });
    const dragEmit = wrapper.emitted('navigate')?.[1] as [number, number] | undefined;
    expect(dragEmit).toBeDefined();
    expect(dragEmit![0]).toBeGreaterThan(firstEmit![0]);
    expect(dragEmit![1]).toBeGreaterThan(firstEmit![1]);

    await canvas.trigger('pointerup', { clientX: 240, clientY: 140, pointerId: 1 });
    wrapper.unmount();
  });

  it('renders TextSearchPanel results, navigates matches, and projects oriented CHR0 parallelograms', async () => {
    const matches: TextSearchMatch[] = [
      {
        runIndex: 0,
        text: '主轴线 A-01 建筑平面图',
        matchStartChar: 9,
        matchCharCount: 5,
        viewportId: 0,
        layerId: 0,
        entityRef: 1,
        runBboxRte: [10, 20, 80, 38],
        charBoxes: [
          { originRte: [10, 20], advU: [10, 2], heightV: [-2, 12] },
        ],
      },
      {
        runIndex: 1,
        text: '一层建筑平面图',
        matchStartChar: 2,
        matchCharCount: 5,
        viewportId: 0,
        layerId: 0,
        entityRef: 2,
        runBboxRte: [100, 20, 170, 38],
        charBoxes: [
          { originRte: [100, 20], advU: [10, 0], heightV: [0, 12] },
        ],
      },
    ];

    const wrapper = mount(TextSearchPanel, {
      props: {
        open: true,
        query: '建筑平面图',
        caseSensitive: false,
        loadingIndex: false,
        searching: false,
        indexError: null,
        results: matches,
        activeResultIndex: 0,
        hasActiveDrawing: true,
      },
    });

    expect(wrapper.find('[data-testid="search-count"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="search-prev"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="search-next"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="search-case-toggle"]').exists()).toBe(false);

    expect(wrapper.find('[data-testid="search-results-list"]').exists()).toBe(true);
    const items = wrapper.findAll('[data-testid^="search-result-"]');
    expect(items.length).toBe(2);

    await wrapper.get('[data-testid="search-result-1"]').trigger('click');
    expect(wrapper.emitted('selectResult')?.[0]).toEqual([1, matches[1]]);

    await wrapper.get('[data-testid="search-input"]').trigger('keydown', { key: 'Enter' });
    expect(wrapper.emitted('nextResult')?.length).toBe(1);

    await wrapper.get('[data-testid="search-input"]').trigger('keydown', { key: 'Enter', shiftKey: true });
    expect(wrapper.emitted('prevResult')?.length).toBe(1);

    await wrapper.setProps({ results: [], activeResultIndex: -1 });
    expect(wrapper.find('[data-testid="search-empty"]').exists()).toBe(true);

    // Verify oriented CHR0 parallelogram corner projection
    const cam = new CadCamera();
    cam.setViewport(800, 600, 1);
    cam.setOrigin([1000, 2000]);
    cam.centerX = 1000;
    cam.centerY = 2000;
    cam.scale = 2;
    const quad = projectCharBoxParallelogram(
      { originRte: [10, 20], advU: [10, 5], heightV: [-3, 12] },
      cam,
    );
    expect(quad).toHaveLength(4);
    // p0 = (1010, 2020) -> screen (400 + 20, 300 - 40) = (420, 260)
    expect(quad[0]![0]).toBeCloseTo(420, 5);
    expect(quad[0]![1]).toBeCloseTo(260, 5);
    // p1 = origin + advU = (1020, 2025) -> screen (440, 250)
    expect(quad[1]![0]).toBeCloseTo(440, 5);
    expect(quad[1]![1]).toBeCloseTo(250, 5);
    // p2 = origin + advU + heightV = (1017, 2037) -> screen (434, 226)
    expect(quad[2]![0]).toBeCloseTo(434, 5);
    expect(quad[2]![1]).toBeCloseTo(226, 5);
    // p3 = origin + heightV = (1007, 2032) -> screen (414, 236)
    expect(quad[3]![0]).toBeCloseTo(414, 5);
    expect(quad[3]![1]).toBeCloseTo(236, 5);

    wrapper.unmount();
  });
});

describe('M2d Workbench App integration (B-01/B-02/B-07/B-10/B-11/B-12 + companion rasters)', () => {
  it('handles batch multi-file upload, tab close, grid overview toggle, gray theme meta safety, Stage-2 missing raster upload, and Ctrl+F search', async () => {
    let uploadSeq = 0;
    let companionUploadCalls = 0;
    let searchFetchCalls = 0;
    const uploadedImageCounts: number[] = [];

    // Ensure meta[name="color-scheme"] exists in test document head.
    let meta = document.querySelector<HTMLMetaElement>('meta[name="color-scheme"]');
    if (!meta) {
      meta = document.createElement('meta');
      meta.setAttribute('name', 'color-scheme');
      meta.setAttribute('content', 'light dark');
      document.head.appendChild(meta);
    }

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
          uploadSeq += 1;
          const form = init.body as FormData;
          const fileEntry = form.get('file') as File | null;
          const imageEntries = form.getAll('images');
          uploadedImageCounts.push(imageEntries.length);
          const id = `batch-doc-${uploadSeq}`;
          return new Response(
            JSON.stringify(
              makeDoc(id, fileEntry?.name ?? `sheet-${uploadSeq}.dxf`, {
                missingImages: uploadSeq === 2 ? ['missing_photo.png'] : [],
                rasterBindings: {},
                layouts: [
                  {
                    layoutId: `${id}-model`,
                    layoutIndex: 0,
                    name: 'Model',
                    isPaper: false,
                    primCount: 24,
                    xcfRawLen: 64,
                    xcfStoredLen: 64,
                    etag: 'e1',
                    xcfUrl: `/api/v1/drawings/${id}/layouts/${id}-model/xcf`,
                    searchUrl: `/api/v1/drawings/${id}/layouts/${id}-model/search.xcf`,
                  },
                ],
              }),
            ),
            { status: 201, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.includes('/images') && init?.method === 'POST') {
          companionUploadCalls += 1;
          return new Response(
            JSON.stringify(
              makeDoc('batch-doc-2', 'sheet-2.dxf', {
                missingImages: [],
                rasterBindings: { 'missing_photo.png': 'deadbeef00000001' },
                layouts: [
                  {
                    layoutId: 'batch-doc-2-model',
                    layoutIndex: 0,
                    name: 'Model',
                    isPaper: false,
                    primCount: 24,
                    xcfRawLen: 64,
                    xcfStoredLen: 64,
                    etag: 'e1',
                    xcfUrl: '/api/v1/drawings/batch-doc-2/layouts/batch-doc-2-model/xcf',
                    searchUrl: '/api/v1/drawings/batch-doc-2/layouts/batch-doc-2-model/search.xcf',
                  },
                ],
              }),
            ),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/search.xcf')) {
          searchFetchCalls += 1;
          return new Response(new Uint8Array(64), { status: 200 });
        }
        if (url.includes('/xcf')) {
          return new Response(new Uint8Array(64), { status: 200 });
        }
        return new Response('Not Found', { status: 404 });
      },
    });

    const wrapper = mount(App, { props: { client }, attachTo: document.body });

    // Multi-file batch upload: 2 DXFs + 1 companion PNG (with real PNG magic bytes)
    const pngHeader = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0]);
    const inputEl = wrapper.get('[data-testid="file-input"]').element as HTMLInputElement;
    expect(inputEl.multiple).toBe(true);
    Object.defineProperty(inputEl, 'files', {
      value: [
        new File(['0\nEOF\n'], 'sheet-1.dxf'),
        new File(['0\nEOF\n'], 'sheet-2.dxf'),
        new File([pngHeader], 'site.png'),
      ],
      configurable: true,
    });
    await wrapper.get('[data-testid="file-input"]').trigger('change');

    await vi.waitFor(() => {
      expect(wrapper.get('[data-testid="active-drawing-title"]').text()).toBe('sheet-2.dxf');
    });
    expect(uploadedImageCounts).toEqual([1, 1]);

    // Missing images banner should appear for batch-doc-2
    expect(wrapper.find('[data-testid="missing-images-banner"]').exists()).toBe(true);

    // Stage-2 companion raster upload clears missingImages
    const companionInput = wrapper.get('[data-testid="companion-file-input"]')
      .element as HTMLInputElement;
    Object.defineProperty(companionInput, 'files', {
      value: [new File(['png2'], 'missing_photo.png')],
      configurable: true,
    });
    await wrapper.get('[data-testid="companion-file-input"]').trigger('change');
    await vi.waitFor(() => {
      expect(companionUploadCalls).toBe(1);
      expect(wrapper.find('[data-testid="missing-images-banner"]').exists()).toBe(false);
    });

    // Switching to 图纸库 lists both uploaded drawings and selecting batch-doc-1 returns to 审阅台
    await wrapper.get('[data-testid="nav-tab-library"]').trigger('click');
    expect(wrapper.find('[data-testid="library-row-batch-doc-1"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="library-row-batch-doc-2"]').exists()).toBe(true);
    await wrapper.get('[data-testid="library-open-batch-doc-1"]').trigger('click');
    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="drawing-library-view"]').exists()).toBe(false);
      expect(wrapper.get('[data-testid="active-drawing-title"]').text()).toBe('sheet-1.dxf');
    });

    // Gray theme sets data-theme="gray" and NEVER writes "gray" into <meta name="color-scheme">
    await wrapper.get('[data-testid="btn-display-settings"]').trigger('click');
    await wrapper.get('[data-testid="theme-option-gray"]').trigger('click');
    expect(document.documentElement.getAttribute('data-theme')).toBe('gray');
    expect(meta.getAttribute('content')).toBe('dark');
    expect(localStorage.getItem('xcad-color-scheme')).toBe('gray');

    // Ctrl+F opens search panel and lazily fetches search.xcf
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'f', ctrlKey: true }));
    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="text-search-panel"]').exists()).toBe(true);
      expect(searchFetchCalls).toBeGreaterThanOrEqual(1);
    });

    // Removing a drawing in 图纸库 via ⋯ -> 清空审阅缓存 (confirms local-only session drawing) removes it from the list
    await wrapper.get('[data-testid="nav-tab-library"]').trigger('click');
    await wrapper.get('[data-testid="library-more-batch-doc-2"]').trigger('click');
    let clearDoc2Btn: HTMLButtonElement | null = null;
    await vi.waitFor(() => {
      clearDoc2Btn = document.body.querySelector(
        '[data-testid="library-clear-cache-batch-doc-2"]',
      ) as HTMLButtonElement | null;
      expect(clearDoc2Btn).not.toBeNull();
    });
    clearDoc2Btn!.click();
    await vi.waitFor(() => {
      expect(
        wrapper.find('[data-testid="library-clear-cache-confirm-dialog"][open]').exists(),
      ).toBe(true);
    });
    await wrapper.get('[data-testid="library-clear-cache-confirm-btn"]').trigger('click');
    expect(wrapper.find('[data-testid="library-row-batch-doc-2"]').exists()).toBe(false);
    await wrapper.get('[data-testid="nav-tab-workbench"]').trigger('click');

    // Restore default dark theme cleanly (re-open non-blocking DisplaySettingsPanel)
    await wrapper.get('[data-testid="btn-display-settings"]').trigger('click');
    await wrapper.get('[data-testid="theme-option-dark"]').trigger('click');
    wrapper.unmount();
    client.dispose();
  });

  it('does not commit or resurrect an inactive tab that is closed while its XCF fetch is still in flight', async () => {
    let resolveTabBFetch!: (res: Response) => void;
    const tabBFetchPromise = new Promise<Response>((res) => {
      resolveTabBFetch = res;
    });
    let uploadSeq = 0;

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
          uploadSeq += 1;
          const id = uploadSeq === 1 ? 'tab-b' : 'tab-a';
          return new Response(
            JSON.stringify(makeDoc(id, `${id}.dxf`)),
            { status: 201, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.includes('/tab-b/layouts/')) {
          return tabBFetchPromise;
        }
        if (url.includes('/xcf')) {
          return new Response(new Uint8Array(64), { status: 200 });
        }
        return new Response('Not Found', { status: 404 });
      },
    });

    const wrapper = mount(App, { props: { client }, attachTo: document.body });
    const inputEl = wrapper.get('[data-testid="file-input"]').element as HTMLInputElement;
    // Batch upload [tab-b, tab-a] -> last uploaded (`tab-a`) becomes active immediately; `tab-b` is cold!
    Object.defineProperty(inputEl, 'files', {
      value: [new File(['0\nEOF\n'], 'tab-b.dxf'), new File(['0\nEOF\n'], 'tab-a.dxf')],
      configurable: true,
    });
    await wrapper.get('[data-testid="file-input"]').trigger('change');

    await vi.waitFor(() => {
      expect(wrapper.get('[data-testid="active-drawing-title"]').text()).toBe('tab-a.dxf');
    });

    // Open 图纸库, trigger cold `tab-b` (starts slow fetch), then immediately remove `tab-b` BEFORE its fetch completes!
    await wrapper.get('[data-testid="nav-tab-library"]').trigger('click');
    expect(wrapper.find('[data-testid="library-row-tab-b"]').exists()).toBe(true);
    await wrapper.get('[data-testid="library-open-tab-b"]').trigger('click');
    await wrapper.get('[data-testid="nav-tab-library"]').trigger('click');
    await wrapper.get('[data-testid="library-more-tab-b"]').trigger('click');
    let clearTabBBtn: HTMLButtonElement | null = null;
    await vi.waitFor(() => {
      clearTabBBtn = document.body.querySelector(
        '[data-testid="library-clear-cache-tab-b"]',
      ) as HTMLButtonElement | null;
      expect(clearTabBBtn).not.toBeNull();
    });
    clearTabBBtn!.click();
    await vi.waitFor(() => {
      expect(
        wrapper.find('[data-testid="library-clear-cache-confirm-dialog"][open]').exists(),
      ).toBe(true);
    });
    await wrapper.get('[data-testid="library-clear-cache-confirm-btn"]').trigger('click');
    expect(wrapper.find('[data-testid="library-row-tab-b"]').exists()).toBe(false);

    // Resolve `tab-b`'s late fetch -> `tab-a` MUST stay active and `tab-b` MUST NOT commit!
    resolveTabBFetch(new Response(new Uint8Array(64), { status: 200 }));
    await new Promise((r) => setTimeout(r, 25));
    expect(wrapper.find('[data-testid="library-row-tab-b"]').exists()).toBe(false);
    await wrapper.get('[data-testid="nav-tab-workbench"]').trigger('click');
    expect(wrapper.get('[data-testid="active-drawing-title"]').text()).toBe('tab-a.dxf');

    wrapper.unmount();
    client.dispose();
  });
});
