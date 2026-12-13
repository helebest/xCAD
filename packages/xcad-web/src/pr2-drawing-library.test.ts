import { mount } from '@vue/test-utils';
import { XCadClient, type DrawingDetailDto, type DrawingSummaryDto } from '@xcad/sdk';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import App from './App.vue';
import DrawingLibraryView from './components/DrawingLibraryView.vue';
import UploadDrawingDialog from './components/UploadDrawingDialog.vue';
import {
  MAX_MULTIPART_BODY_BUDGET_BYTES,
  chunkCompanionImageUploads,
} from './file-grouping';
import {
  DEFAULT_GRID_PAGE_SIZE,
  DEFAULT_LIST_PAGE_SIZE,
  LIBRARY_PAGE_SIZE_OPTIONS,
  LIBRARY_STORAGE_PAGE_SIZE_KEY,
  LIBRARY_STORAGE_VIEW_KEY,
  filterLibraryDrawings,
  mergeLibraryDrawings,
  paginateLibraryDrawings,
  readSavedLibraryPageSize,
  readSavedLibraryViewMode,
  saveLibraryPageSize,
  saveLibraryViewMode,
  type LibraryDrawingItem,
} from './lib/drawing-library-store';

function makeSummary(index: number, title?: string): DrawingSummaryDto {
  const baseMs = 1_700_000_000_000;
  return {
    docId: `doc-${index}`,
    title: title ?? `plan-sheet-${String(index).padStart(2, '0')}.dwg`,
    latestRevId: `rev-${index}`,
    createdAtMs: baseMs + index * 1000,
    updatedAtMs: baseMs + index * 1000,
  };
}

function makeDetail(index: number, title?: string): DrawingDetailDto {
  return {
    docId: `doc-${index}`,
    title: title ?? `plan-sheet-${String(index).padStart(2, '0')}.dwg`,
    revId: `rev-${index}`,
    revNo: 2,
    sourceSha256: `sha-${index}`,
    sourceFormat: 'dwg',
    status: 'ready',
    createdAtMs: 1_700_000_000_000 + index * 1000,
    layouts: [
      {
        layoutId: `lay-${index}-model`,
        layoutIndex: 0,
        name: 'Model',
        isPaper: false,
        primCount: 120,
        xcfRawLen: 512,
        xcfStoredLen: 256,
        etag: `etag-${index}`,
        xcfUrl: `/api/v1/drawings/doc-${index}/layouts/lay-${index}-model/xcf`,
      },
    ],
  };
}

describe('PR 2 — Drawing Library Workspace (drawing-library-store, DrawingLibraryView, UploadDrawingDialog)', () => {
  beforeEach(() => {
    localStorage.clear();
  });

  describe('drawing-library-store', () => {
    it('merges real server summaries with in-session drawings, cached thumbnails, and annotation counts without inventing fake metadata', () => {
      const serverSummaries = [makeSummary(1, 'arch-floor-01.dwg'), makeSummary(2, 'struct-beam-02.dxf')];
      const sessionDrawings = [makeDetail(1, 'arch-floor-01.dwg')];

      const merged = mergeLibraryDrawings({
        serverSummaries,
        sessionDrawings,
        activeDocId: 'doc-1',
        getThumbnail: (docId) => (docId === 'doc-1' ? 'data:image/png;base64,AAA' : null),
        getAnnotationCount: (docId) => (docId === 'doc-1' ? 5 : null),
      });

      expect(merged).toHaveLength(2);
      const doc1 = merged.find((d) => d.docId === 'doc-1')!;
      const doc2 = merged.find((d) => d.docId === 'doc-2')!;

      expect(doc1.isInSession).toBe(true);
      expect(doc1.isActive).toBe(true);
      expect(doc1.revNo).toBe(2);
      expect(doc1.thumbnailDataUrl).toBe('data:image/png;base64,AAA');
      expect(doc1.annotationCount).toBe(5);

      expect(doc2.isInSession).toBe(false);
      expect(doc2.isActive).toBe(false);
      expect(doc2.revNo).toBeNull();
      expect(doc2.annotationCount).toBeNull();
    });

    it('filters by keyword and paginates with default 12 (grid) / 20 (list) and 12/20/50/100 localStorage persistence', () => {
      expect(DEFAULT_GRID_PAGE_SIZE).toBe(12);
      expect(DEFAULT_LIST_PAGE_SIZE).toBe(20);
      expect([...LIBRARY_PAGE_SIZE_OPTIONS]).toEqual([12, 20, 50, 100]);

      expect(readSavedLibraryViewMode()).toBe('grid');
      expect(readSavedLibraryPageSize('grid')).toBe(12);
      expect(readSavedLibraryPageSize('list')).toBe(20);

      saveLibraryViewMode('list');
      saveLibraryPageSize(50);
      expect(localStorage.getItem(LIBRARY_STORAGE_VIEW_KEY)).toBe('list');
      expect(localStorage.getItem(LIBRARY_STORAGE_PAGE_SIZE_KEY)).toBe('50');
      expect(readSavedLibraryViewMode()).toBe('list');
      expect(readSavedLibraryPageSize('grid')).toBe(50);

      const items: LibraryDrawingItem[] = Array.from({ length: 25 }, (_, i) => ({
        docId: `doc-${i + 1}`,
        title: i % 5 === 0 ? `hvac-plan-${i + 1}.dwg` : `arch-sheet-${i + 1}.dwg`,
        latestRevId: `rev-${i + 1}`,
        revNo: 1,
        createdAtMs: 1_700_000_000_000 + i * 1000,
        updatedAtMs: 1_700_000_000_000 + i * 1000,
        layoutCount: 1,
        thumbnailDataUrl: null,
        annotationCount: null,
        missingImages: [],
        isInSession: false,
        isActive: false,
      }));

      const filtered = filterLibraryDrawings(items, 'HVAC');
      expect(filtered).toHaveLength(5);

      const page1 = paginateLibraryDrawings(items, 1, 12);
      expect(page1.items).toHaveLength(12);
      expect(page1.totalPages).toBe(3);
      expect(page1.currentPage).toBe(1);

      const page3 = paginateLibraryDrawings(items, 3, 12);
      expect(page3.items).toHaveLength(1);
      expect(page3.currentPage).toBe(3);

      // Out-of-bounds page clamps cleanly
      const clamped = paginateLibraryDrawings(items, 99, 12);
      expect(clamped.currentPage).toBe(3);
    });
  });

  describe('DrawingLibraryView.vue', () => {
    function buildItems(count: number): LibraryDrawingItem[] {
      return Array.from({ length: count }, (_, idx) => ({
        docId: `doc-${idx + 1}`,
        title: idx === 0 ? 'arch-ground-floor.dwg' : `struct-grid-${String(idx + 1).padStart(2, '0')}.dxf`,
        latestRevId: `rev-${idx + 1}`,
        revNo: idx === 0 ? 3 : null,
        createdAtMs: 1_700_000_000_000 - idx * 60_000,
        updatedAtMs: 1_700_000_000_000 - idx * 60_000,
        layoutCount: idx === 0 ? 2 : null,
        thumbnailDataUrl: idx === 0 ? 'data:image/png;base64,AAA' : null,
        annotationCount: idx === 0 ? 4 : null,
        missingImages: [],
        isInSession: idx === 0,
        isActive: idx === 0,
      }));
    }

    it('renders grid (default 12/page) & list (default 20/page) views, disables unimplemented filters/actions with 待实现, supports page-size switching and search reset to page 1', async () => {
      const items = buildItems(25);
      const wrapper = mount(DrawingLibraryView, {
        props: { items, loading: false, loadError: null },
      });

      // Default view is grid with 12 items on page 1 of 3
      expect(wrapper.find('[data-testid="library-grid-view"]').exists()).toBe(true);
      expect(wrapper.findAll('[data-testid^="library-row-"]')).toHaveLength(12);
      expect(wrapper.get('[data-testid="library-total-count"]').text()).toContain('25');
      expect(wrapper.get('[data-testid="library-page-indicator"]').text()).toContain('1 / 3');

      // Status filters: 全部 active; 批注中/待审核/已通过 disabled with 待实现 tooltip
      expect(wrapper.get('[data-testid="library-filter-all"]').attributes('aria-pressed')).toBe('true');
      for (const id of ['library-filter-annotating', 'library-filter-pending', 'library-filter-approved']) {
        const btn = wrapper.get(`[data-testid="${id}"]`);
        expect((btn.element as HTMLButtonElement).disabled).toBe(true);
        expect(btn.attributes('title')).toContain('待实现');
      }

      // Disabled delete & more buttons carry 待实现 tooltip
      const delBtn = wrapper.get('[data-testid="library-delete-disabled-doc-1"]');
      const moreBtn = wrapper.get('[data-testid="library-more-disabled-doc-1"]');
      expect((delBtn.element as HTMLButtonElement).disabled).toBe(true);
      expect(delBtn.attributes('title')).toContain('待实现');
      expect((moreBtn.element as HTMLButtonElement).disabled).toBe(true);
      expect(moreBtn.attributes('title')).toContain('待实现');

      // Go to page 2, then type a search keyword -> must reset to page 1
      await wrapper.get('[data-testid="library-page-next"]').trigger('click');
      expect(wrapper.get('[data-testid="library-page-indicator"]').text()).toContain('2 / 3');

      await wrapper.get('[data-testid="library-search-input"]').setValue('arch-ground');
      expect(wrapper.findAll('[data-testid^="library-row-"]')).toHaveLength(1);
      expect(wrapper.get('[data-testid="library-page-indicator"]').text()).toContain('1 / 1');

      // Non-matching search shows empty search state with 清空筛选
      await wrapper.get('[data-testid="library-search-input"]').setValue('non-existent-sheet');
      expect(wrapper.find('[data-testid="library-search-empty"]').exists()).toBe(true);
      await wrapper.get('[data-testid="library-clear-filters-btn"]').trigger('click');
      expect(wrapper.findAll('[data-testid^="library-row-"]')).toHaveLength(12);

      // Switch to list view -> defaults to 20 items/page before manual pageSize override
      await wrapper.get('[data-testid="library-view-list"]').trigger('click');
      expect(wrapper.find('[data-testid="library-list-view"]').exists()).toBe(true);
      expect(wrapper.findAll('[data-testid^="library-row-"]')).toHaveLength(20);
      expect(wrapper.get('[data-testid="library-page-indicator"]').text()).toContain('1 / 2');

      // Unimplemented list columns render "--" with title="待实现"
      const listRow2 = wrapper.get('[data-testid="library-row-doc-2"]');
      expect(listRow2.findAll('[title="待实现"]').length).toBeGreaterThanOrEqual(3);

      // Change page size to 50 -> all 25 rows fit on 1 page and persist to localStorage
      await wrapper.get('[data-testid="library-page-size-select"]').setValue('50');
      expect(wrapper.findAll('[data-testid^="library-row-"]')).toHaveLength(25);
      expect(localStorage.getItem(LIBRARY_STORAGE_PAGE_SIZE_KEY)).toBe('50');

      // Open action emits openDrawing with item
      await wrapper.get('[data-testid="library-open-doc-2"]').trigger('click');
      expect(wrapper.emitted('openDrawing')?.[0]?.[0]).toMatchObject({ docId: 'doc-2' });

      wrapper.unmount();
    });
  });

  describe('UploadDrawingDialog.vue', () => {
    it('validates <= 100 MB limit, disables unimplemented review metadata with 待实现, and uploads valid files through real handler', async () => {
      const uploadFile = vi.fn(async (file: File) => makeDetail(99, file.name));
      const wrapper = mount(UploadDrawingDialog, {
        props: {
          open: true,
          uploadFile,
        },
      });

      // Disabled metadata fields marked 待实现
      const statusSel = wrapper.get('[data-testid="upload-initial-status-select"]');
      const assigneeSel = wrapper.get('[data-testid="upload-assignee-select"]');
      expect((statusSel.element as HTMLSelectElement).disabled).toBe(true);
      expect(statusSel.attributes('title')).toContain('待实现');
      expect((assigneeSel.element as HTMLSelectElement).disabled).toBe(true);
      expect(assigneeSel.attributes('title')).toContain('待实现');

      // Queue one valid DXF and one oversized (> 100 MB) DWG
      const validFile = new File(['0\nEOF\n'], 'floor-plan-v1.dxf', { type: 'application/dxf' });
      const hugeFile = new File(['x'], 'oversized-site.dwg', { type: 'application/octet-stream' });
      Object.defineProperty(hugeFile, 'size', { value: 101 * 1024 * 1024 });

      const inputEl = wrapper.get('[data-testid="upload-dialog-file-input"]').element as HTMLInputElement;
      Object.defineProperty(inputEl, 'files', { value: [validFile, hugeFile], configurable: true });
      await wrapper.get('[data-testid="upload-dialog-file-input"]').trigger('change');

      expect(wrapper.get('[data-testid="upload-file-queue"]').text()).toContain('floor-plan-v1.dxf');
      expect(wrapper.get('[data-testid="upload-file-queue"]').text()).toContain('100 MB');

      // Submit valid files -> uploadFile called ONLY for valid file
      await wrapper.get('[data-testid="btn-confirm-upload"]').trigger('click');
      await vi.waitFor(() => {
        expect(uploadFile).toHaveBeenCalledTimes(1);
        expect(wrapper.find('[data-testid="btn-open-first-uploaded"]').exists()).toBe(true);
      });

      await wrapper.get('[data-testid="btn-open-first-uploaded"]').trigger('click');
      expect(wrapper.emitted('openUploaded')?.[0]?.[0]).toMatchObject({ docId: 'doc-99' });

      wrapper.unmount();
    });

    it('rejects >32 MB companion rasters, excludes unsupported .dwf, blocks close during upload, supports follow-up uploads after a completed batch, and guards async sniff on close', async () => {
      let resolveFirstUpload!: (detail: DrawingDetailDto) => void;
      const firstUploadPromise = new Promise<DrawingDetailDto>((res) => {
        resolveFirstUpload = res;
      });
      const uploadFile = vi
        .fn<(file: File, companions: File[]) => Promise<DrawingDetailDto>>()
        .mockImplementationOnce(() => firstUploadPromise)
        .mockImplementationOnce(async (file) => makeDetail(102, file.name));

      const wrapper = mount(UploadDrawingDialog, {
        props: { open: true, uploadFile },
      });

      // Item 8: .dwf excluded from accept and marked 待实现 in helper copy
      const fileInput = wrapper.get('[data-testid="upload-dialog-file-input"]');
      expect(fileInput.attributes('accept')).not.toContain('.dwf');
      expect(wrapper.get('[data-testid="upload-dropzone"]').text()).toContain('DWF 待实现');

      // Item 6: companion raster > 32 MiB rejected while <= 100 MiB CAD accepted
      const pngHeader = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0]);
      const oversizedRaster = new File([pngHeader], 'huge-site.png', { type: 'image/png' });
      Object.defineProperty(oversizedRaster, 'size', { value: 33 * 1024 * 1024 });
      const firstCad = new File(['0\nEOF\n'], 'batch-one.dxf', { type: 'application/dxf' });

      const inputEl = fileInput.element as HTMLInputElement;
      Object.defineProperty(inputEl, 'files', { value: [firstCad, oversizedRaster], configurable: true });
      await fileInput.trigger('change');
      await vi.waitFor(() => {
        expect(wrapper.get('[data-testid="upload-file-queue"]').text()).toContain('32 MB');
      });

      // Item 2: during upload, header close button is disabled and blocks close
      await wrapper.get('[data-testid="btn-confirm-upload"]').trigger('click');
      const closeBtn = wrapper.get('[data-testid="btn-close-upload-dialog"]').element as HTMLButtonElement;
      expect(closeBtn.disabled).toBe(true);
      await wrapper.get('[data-testid="upload-drawing-dialog"]').trigger('close');
      expect(wrapper.emitted('close')).toBeUndefined();

      // Finish first upload
      resolveFirstUpload(makeDetail(101, 'batch-one.dxf'));
      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="btn-open-first-uploaded"]').exists()).toBe(true);
      });
      expect(closeBtn.disabled).toBe(false);

      // Item 4: queuing a new CAD file after a completed batch re-exposes 开始上传
      const secondCad = new File(['0\nEOF\n'], 'batch-two.dxf', { type: 'application/dxf' });
      Object.defineProperty(inputEl, 'files', { value: [secondCad], configurable: true });
      await fileInput.trigger('change');
      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="btn-confirm-upload"]').exists()).toBe(true);
        expect((wrapper.get('[data-testid="btn-confirm-upload"]').element as HTMLButtonElement).disabled).toBe(
          false,
        );
      });
      await wrapper.get('[data-testid="btn-confirm-upload"]').trigger('click');
      await vi.waitFor(() => {
        expect(uploadFile).toHaveBeenCalledTimes(2);
      });

      // Item 5: closing dialog while async sniff is pending discards stale files on reopen
      let resolveSlowSlice!: (buf: ArrayBuffer) => void;
      const slowRaster = new File([pngHeader], 'slow-raster.png', { type: 'image/png' });
      Object.defineProperty(slowRaster, 'slice', {
        value: () => ({
          arrayBuffer: () =>
            new Promise<ArrayBuffer>((res) => {
              resolveSlowSlice = res;
            }),
        }),
      });
      Object.defineProperty(inputEl, 'files', { value: [slowRaster], configurable: true });
      await fileInput.trigger('change');
      await wrapper.setProps({ open: false });
      resolveSlowSlice(pngHeader.buffer);
      await new Promise((r) => setTimeout(r, 15));
      await wrapper.setProps({ open: true });
      expect(wrapper.find('[data-testid="upload-file-queue"]').exists()).toBe(false);

      wrapper.unmount();
    });

    it('chunks companion image uploads by both 64-file cap and 240 MiB multipart byte budget', () => {
      const makeSizedPng = (name: string, size: number): File => {
        const f = new File(['x'], name, { type: 'image/png' });
        Object.defineProperty(f, 'size', { value: size });
        return f;
      };
      // 90 MiB CAD + five 30 MiB rasters => first batch fits 5*30=150 + 90 = 240 MiB; a 6th spills to chunk 1
      const rasters = Array.from({ length: 6 }, (_, i) => makeSizedPng(`img-${i}.png`, 30 * 1024 * 1024));
      const chunks = chunkCompanionImageUploads(rasters, 64, {
        maxBatchBytes: MAX_MULTIPART_BODY_BUDGET_BYTES,
        firstBatchReservedBytes: 90 * 1024 * 1024,
      });
      expect(chunks).toHaveLength(2);
      expect(chunks[0]).toHaveLength(5);
      expect(chunks[1]).toHaveLength(1);

      // 230 MiB CAD + 20 MiB raster => batch 0 must be empty [] so raster spills cleanly to follow-up chunk
      const spillChunks = chunkCompanionImageUploads([makeSizedPng('spill.png', 20 * 1024 * 1024)], 64, {
        maxBatchBytes: MAX_MULTIPART_BODY_BUDGET_BYTES,
        firstBatchReservedBytes: 230 * 1024 * 1024,
      });
      expect(spillChunks).toHaveLength(2);
      expect(spillChunks[0]).toHaveLength(0);
      expect(spillChunks[1]).toHaveLength(1);
    });
  });

  describe('App.vue PR 2 Drawing Library & UploadDialog integration', () => {
    it('loads GET /api/v1/drawings on entering 图纸库, opens server drawing into 审阅台, and opens UploadDrawingDialog from 添加图纸 CTA', async () => {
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
              JSON.stringify([makeSummary(10, 'server-plan-10.dwg')]),
              { status: 200, headers: { 'Content-Type': 'application/json' } },
            );
          }
          if (url.endsWith('/api/v1/drawings/doc-10')) {
            return new Response(
              JSON.stringify(makeDetail(10, 'server-plan-10.dwg')),
              { status: 200, headers: { 'Content-Type': 'application/json' } },
            );
          }
          if (url.includes('/xcf')) {
            return new Response(new Uint8Array(64), { status: 200 });
          }
          return new Response('Not Found', { status: 404 });
        },
      });

      const wrapper = mount(App, { props: { client } });

      await wrapper.get('[data-testid="nav-tab-library"]').trigger('click');
      await vi.waitFor(() => {
        expect(listCalls).toBeGreaterThanOrEqual(1);
        expect(wrapper.find('[data-testid="library-row-doc-10"]').exists()).toBe(true);
      });

      // Clicking 添加图纸 opens UploadDrawingDialog
      await wrapper.get('[data-testid="btn-add-drawing"]').trigger('click');
      expect(wrapper.find('[data-testid="upload-drawing-dialog"][open]').exists()).toBe(true);
      await wrapper.get('[data-testid="btn-close-upload-dialog"]').trigger('click');
      await wrapper.get('[data-testid="upload-drawing-dialog"]').trigger('close');

      // Clicking 打开 loads server drawing via GET /api/v1/drawings/doc-10 and switches to 审阅台
      await wrapper.get('[data-testid="library-open-doc-10"]').trigger('click');
      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="drawing-library-view"]').exists()).toBe(false);
        expect(wrapper.get('[data-testid="active-drawing-title"]').text()).toBe('server-plan-10.dwg');
      });

      wrapper.unmount();
      client.dispose();
    });

    it('ignores stale cold-open getDrawing responses (Item 1) and preserves document-wide annotation counts across empty layout switches (Item 3)', async () => {
      let resolveSlowA!: (res: Response) => void;
      const slowAPromise = new Promise<Response>((res) => {
        resolveSlowA = res;
      });

      const docBDetail: DrawingDetailDto = {
        ...makeDetail(20, 'fast-plan-b.dwg'),
        layouts: [
          ...makeDetail(20, 'fast-plan-b.dwg').layouts,
          {
            layoutId: 'lay-20-paper',
            layoutIndex: 1,
            name: 'Layout1',
            isPaper: true,
            primCount: 10,
            xcfRawLen: 128,
            xcfStoredLen: 64,
            etag: 'etag-20-paper',
            xcfUrl: '/api/v1/drawings/doc-20/layouts/lay-20-paper/xcf',
          },
        ],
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
          if (url.endsWith('/api/v1/drawings')) {
            return new Response(
              JSON.stringify([
                makeSummary(19, 'slow-plan-a.dwg'),
                makeSummary(20, 'fast-plan-b.dwg'),
              ]),
              { status: 200, headers: { 'Content-Type': 'application/json' } },
            );
          }
          if (url.endsWith('/api/v1/drawings/doc-19')) {
            return slowAPromise;
          }
          if (url.endsWith('/api/v1/drawings/doc-20')) {
            return new Response(JSON.stringify(docBDetail), {
              status: 200,
              headers: { 'Content-Type': 'application/json' },
            });
          }
          // Document-wide annotations (no layoutName query) returns 3 annotations across layouts,
          // while Layout1 layout-filtered query returns 0 annotations.
          if (url.endsWith('/api/v1/drawings/doc-20/annotations')) {
            return new Response(JSON.stringify([{ annotationId: 'a1' }, { annotationId: 'a2' }, { annotationId: 'a3' }]), {
              status: 200,
              headers: { 'Content-Type': 'application/json' },
            });
          }
          if (url.includes('/api/v1/drawings/doc-20/annotations?')) {
            return new Response(JSON.stringify([]), {
              status: 200,
              headers: { 'Content-Type': 'application/json' },
            });
          }
          if (url.includes('/bookmarks')) {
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

      const wrapper = mount(App, { props: { client } });

      await wrapper.get('[data-testid="nav-tab-library"]').trigger('click');
      await vi.waitFor(() => {
        expect(wrapper.find('[data-testid="library-row-doc-19"]').exists()).toBe(true);
        expect(wrapper.find('[data-testid="library-row-doc-20"]').exists()).toBe(true);
      });

      // Click slow server doc-19 first, then immediately click fast server doc-20
      await wrapper.get('[data-testid="library-open-doc-19"]').trigger('click');
      await wrapper.get('[data-testid="library-open-doc-20"]').trigger('click');

      await vi.waitFor(() => {
        expect(wrapper.get('[data-testid="active-drawing-title"]').text()).toBe('fast-plan-b.dwg');
      });

      // Now resolve slow doc-19 late -> doc-20 MUST stay active!
      resolveSlowA(
        new Response(JSON.stringify(makeDetail(19, 'slow-plan-a.dwg')), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        }),
      );
      await new Promise((r) => setTimeout(r, 25));
      expect(wrapper.get('[data-testid="active-drawing-title"]').text()).toBe('fast-plan-b.dwg');

      // Switch to empty Paper layout (Layout1) -> return to 图纸库 -> document-wide count stays 3 (not 0!)
      await wrapper.get('[data-testid="layout-btn-Layout1"]').trigger('click');
      await wrapper.get('[data-testid="nav-tab-library"]').trigger('click');
      await vi.waitFor(() => {
        expect(wrapper.get('[data-testid="library-row-doc-20"]').text()).toContain('3 批注');
      });

      wrapper.unmount();
      client.dispose();
    });
  });
});
