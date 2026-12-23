import { mount } from '@vue/test-utils';
import { XCadClient, type DrawingDetailDto } from '@xcad/sdk';
import { describe, expect, it, vi } from 'vitest';
import App from './App.vue';
import UploadDrawingDialog from './components/UploadDrawingDialog.vue';
import { Dialog } from './components/ui/dialog';
import { pickPreferredThumbnailLayout, resolveLibraryThumbnailSrc } from './lib/drawing-library-store';

function makeDetail(index: number, title?: string): DrawingDetailDto {
  return {
    docId: `doc-stitch-${index}`,
    title: title ?? `sheet-${index}.dwg`,
    revId: `rev-${index}`,
    revNo: 1,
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
        primCount: 42,
        xcfRawLen: 256,
        xcfStoredLen: 128,
        etag: `etag-${index}`,
        xcfUrl: `/api/v1/drawings/doc-stitch-${index}/layouts/lay-${index}-model/xcf`,
      },
    ],
  };
}

describe('Add Drawing Modal Stitch v2 (Dialog.vue + UploadDrawingDialog.vue)', () => {
  it('supports optional #title-icon slot and headerClass on Dialog.vue while keeping default dialogs intact', () => {
    const defaultWrap = mount(Dialog, {
      props: {
        open: true,
        title: '默认弹窗',
        titleId: 'default-dlg-title',
      },
      slots: {
        default: '<p>Body</p>',
      },
    });
    expect(defaultWrap.find('#default-dlg-title').text()).toBe('默认弹窗');
    const defaultHeader = defaultWrap.find('#default-dlg-title').element.parentElement?.parentElement;
    expect(defaultHeader?.className).toContain('px-4');
    expect(defaultHeader?.className).toContain('py-3');
    defaultWrap.unmount();

    const customWrap = mount(Dialog, {
      props: {
        open: true,
        title: '添加图纸',
        titleId: 'custom-dlg-title',
        headerClass: 'px-5 py-4',
      },
      slots: {
        'title-icon': '<span data-testid="custom-title-icon">+</span>',
        default: '<p>Body</p>',
      },
    });
    expect(customWrap.find('[data-testid="custom-title-icon"]').exists()).toBe(true);
    const customHeader = customWrap.find('#custom-dlg-title').element.parentElement?.parentElement;
    expect(customHeader?.className).toContain('px-5');
    expect(customHeader?.className).toContain('py-4');
    customWrap.unmount();
  });

  it('renders Stitch v2 shell without 待实现 dropdowns, exact dropzone copy, disabled 确认 CTA, and rejects .dwf/.pdf with 不支持的文件格式', async () => {
    const uploadFile = vi.fn(async (file: File) => makeDetail(1, file.name));
    const wrapper = mount(UploadDrawingDialog, {
      props: {
        open: true,
        uploadFile,
      },
    });

    // Zero 待实现 copy or disabled workflow metadata selects
    expect(wrapper.html()).not.toContain('待实现');
    expect(wrapper.find('[data-testid="upload-initial-status-select"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="upload-assignee-select"]').exists()).toBe(false);

    // Header has title-icon + 添加图纸
    expect(wrapper.get('#upload-drawing-dialog-title').text()).toBe('添加图纸');
    expect(wrapper.find('#upload-drawing-dialog-title').element.previousElementSibling).not.toBeNull();

    // Exact Stitch dropzone copy
    const dropzone = wrapper.get('[data-testid="upload-dropzone"]');
    expect(dropzone.text()).toContain('拖拽图纸到此处，或点击上传');
    expect(dropzone.text()).toContain('支持 DWG / DXF，最大 100 MB');
    expect(dropzone.text()).not.toContain('DWF 待实现');

    // Footer buttons: 取消 + disabled 确认 (no 开始上传)
    const cancelBtn = wrapper.get('[data-testid="btn-cancel-upload"]');
    const confirmBtn = wrapper.get('[data-testid="btn-confirm-upload"]');
    expect(cancelBtn.text().trim()).toBe('取消');
    expect(confirmBtn.text().trim()).toBe('确认');
    expect((confirmBtn.element as HTMLButtonElement).disabled).toBe(true);

    // Unsupported .dwf and .pdf show 不支持的文件格式 (never DWF 待实现)
    const dwfFile = new File(['(DWF V06.00)'], 'legacy.dwf', { type: 'application/octet-stream' });
    const pdfFile = new File(['%PDF-1.7'], 'spec.pdf', { type: 'application/pdf' });
    const fileInput = wrapper.get('[data-testid="upload-dialog-file-input"]');
    Object.defineProperty(fileInput.element, 'files', {
      value: [dwfFile, pdfFile],
      configurable: true,
    });
    await fileInput.trigger('change');

    await vi.waitFor(() => {
      const queue = wrapper.get('[data-testid="upload-file-queue"]');
      expect(queue.text()).toContain('legacy.dwf');
      expect(queue.text()).toContain('spec.pdf');
      expect(queue.text()).toContain('不支持的文件格式');
      expect(queue.text()).not.toContain('待实现');
    });
    expect(uploadFile).not.toHaveBeenCalled();
    expect((confirmBtn.element as HTMLButtonElement).disabled).toBe(true);

    wrapper.unmount();
  });

  it('auto-uploads valid CAD immediately with segmented progress (uploading -> parsing -> thumbnail -> 解析完成), hides progressbar when done, and emits confirm payload', async () => {
    let resolveUpload!: (detail: DrawingDetailDto) => void;
    let capturedOnProgress: ((loaded: number, total: number) => void) | undefined;
    const uploadFile = vi.fn(
      (
        _file: File,
        _companions: File[],
        options?: { signal: AbortSignal; onUploadProgress: (loaded: number, total: number) => void },
      ) => {
        capturedOnProgress = options?.onUploadProgress;
        return new Promise<DrawingDetailDto>((res) => {
          resolveUpload = res;
        });
      },
    );

    let resolveThumb!: (url: string | null) => void;
    let capturedThumbProgress: ((pct: number) => void) | undefined;
    const generateThumbnail = vi.fn(
      (_detail: DrawingDetailDto, _signal: AbortSignal, onProgress?: (pct: number) => void) => {
        capturedThumbProgress = onProgress;
        return new Promise<string | null>((res) => {
          resolveThumb = res;
        });
      },
    );

    const discardStagedDrawing = vi.fn(async () => {});

    const wrapper = mount(UploadDrawingDialog, {
      props: {
        open: true,
        uploadFile,
        generateThumbnail,
        discardStagedDrawing,
      },
    });

    const cadFile = new File(['0\nSECTION\n0\nEOF\n'], 'A-301_二层结构梁配筋图.dxf', {
      type: 'application/dxf',
    });
    const fileInput = wrapper.get('[data-testid="upload-dialog-file-input"]');
    Object.defineProperty(fileInput.element, 'files', { value: [cadFile], configurable: true });
    await fileInput.trigger('change');

    // Immediately starts uploading without clicking any "开始上传" button
    await vi.waitFor(() => {
      expect(uploadFile).toHaveBeenCalledTimes(1);
    });
    expect(wrapper.get('[data-testid="upload-queue-heading"]').text()).toBe('待添加图纸：1');
    expect(wrapper.find('[role="progressbar"]').exists()).toBe(true);
    expect(
      (wrapper.get('[data-testid="btn-confirm-upload"]').element as HTMLButtonElement).disabled,
    ).toBe(true);

    // Stage A: upload progress 50% -> mapped into 5..65% (35%)
    capturedOnProgress?.(500, 1000);
    await vi.waitFor(() => {
      expect(wrapper.get('[data-testid="upload-file-queue"]').text()).toContain('正在上传图纸... 35%');
    });

    // Stage B: bytes finished -> parsing 72%
    capturedOnProgress?.(1000, 1000);
    await vi.waitFor(() => {
      expect(wrapper.get('[data-testid="upload-file-queue"]').text()).toContain('正在解析图纸... 72%');
    });

    // Stage C: upload resolves -> thumbnail generation 75..99%
    resolveUpload(makeDetail(1, cadFile.name));
    await vi.waitFor(() => {
      expect(generateThumbnail).toHaveBeenCalledTimes(1);
      expect(wrapper.get('[data-testid="upload-file-queue"]').text()).toContain('正在生成缩略图...');
    });
    capturedThumbProgress?.(50);
    await vi.waitFor(() => {
      expect(wrapper.get('[data-testid="upload-file-queue"]').text()).toContain('正在生成缩略图... 87%');
    });
    // Still disabled during thumbnail generation
    expect(
      (wrapper.get('[data-testid="btn-confirm-upload"]').element as HTMLButtonElement).disabled,
    ).toBe(true);

    // Done: progressbar disappears, green 解析完成 shown, 确认 enabled
    resolveThumb('data:image/png;base64,THUMB1');
    await vi.waitFor(() => {
      expect(wrapper.get('[data-testid="upload-file-queue"]').text()).toContain('解析完成');
      expect(wrapper.find('[role="progressbar"]').exists()).toBe(false);
      expect(
        (wrapper.get('[data-testid="btn-confirm-upload"]').element as HTMLButtonElement).disabled,
      ).toBe(false);
    });

    // Click 确认 -> emits confirm + close, zero rollback DELETE calls
    await wrapper.get('[data-testid="btn-confirm-upload"]').trigger('click');
    const confirmEvents = wrapper.emitted('confirm');
    expect(confirmEvents).toHaveLength(1);
    expect(confirmEvents?.[0]?.[0]).toEqual([
      {
        detail: expect.objectContaining({ docId: 'doc-stitch-1', title: cadFile.name }),
        thumbnailDataUrl: 'data:image/png;base64,THUMB1',
      },
    ]);
    expect(wrapper.emitted('close')).toHaveLength(1);
    expect(discardStagedDrawing).not.toHaveBeenCalled();

    wrapper.unmount();
  });

  it('aborts in-flight item on single-item × click and rolls back late-resolving server docId, and rolls back done item on × click', async () => {
    let resolveSlow!: (detail: DrawingDetailDto) => void;
    let slowSignal: AbortSignal | undefined;
    const uploadFile = vi
      .fn()
      .mockImplementationOnce(async (file: File) => makeDetail(10, file.name))
      .mockImplementationOnce(
        (
          _file: File,
          _companions: File[],
          options?: { signal: AbortSignal },
        ) => {
          slowSignal = options?.signal;
          return new Promise<DrawingDetailDto>((res) => {
            resolveSlow = res;
          });
        },
      );
    const discardStagedDrawing = vi.fn(async () => {});

    const wrapper = mount(UploadDrawingDialog, {
      props: {
        open: true,
        uploadFile,
        discardStagedDrawing,
      },
    });

    const fileA = new File(['0\nEOF\n'], 'done-sheet.dxf', { type: 'application/dxf' });
    const fileB = new File(['0\nEOF\n'], 'slow-sheet.dxf', { type: 'application/dxf' });
    const fileInput = wrapper.get('[data-testid="upload-dialog-file-input"]');
    Object.defineProperty(fileInput.element, 'files', { value: [fileA, fileB], configurable: true });
    await fileInput.trigger('change');

    await vi.waitFor(() => {
      expect(uploadFile).toHaveBeenCalledTimes(2);
      expect(wrapper.get('[data-testid="upload-file-queue"]').text()).toContain('解析完成');
    });

    // While fileB is still uploading, 确认 is disabled; clicking fileB's × aborts it immediately
    expect(
      (wrapper.get('[data-testid="btn-confirm-upload"]').element as HTMLButtonElement).disabled,
    ).toBe(true);
    const removeBtnB = wrapper.get('button[aria-label="移除 slow-sheet.dxf"]');
    await removeBtnB.trigger('click');
    expect(slowSignal?.aborted).toBe(true);
    // Now only done-sheet.dxf remains -> 确认 becomes enabled!
    expect(
      (wrapper.get('[data-testid="btn-confirm-upload"]').element as HTMLButtonElement).disabled,
    ).toBe(false);

    // Simulate late race: server still returns doc-stitch-11 for aborted fileB -> MUST immediately rollback via discardStagedDrawing!
    resolveSlow(makeDetail(11, 'slow-sheet.dxf'));
    await vi.waitFor(() => {
      expect(discardStagedDrawing).toHaveBeenCalledWith('doc-stitch-11');
    });

    // Now remove already-done fileA -> rolls back doc-stitch-10 and re-disables 确认
    const removeBtnA = wrapper.get('button[aria-label="移除 done-sheet.dxf"]');
    await removeBtnA.trigger('click');
    expect(discardStagedDrawing).toHaveBeenCalledWith('doc-stitch-10');
    expect(wrapper.find('[data-testid="upload-file-queue"]').exists()).toBe(false);
    expect(
      (wrapper.get('[data-testid="btn-confirm-upload"]').element as HTMLButtonElement).disabled,
    ).toBe(true);

    wrapper.unmount();
  });

  it('keeps header × and footer 取消 enabled mid-upload, aborts all in-flight jobs, and rolls back every staged docId on cancel', async () => {
    let resolveInFlight!: (detail: DrawingDetailDto) => void;
    let capturedSignal: AbortSignal | undefined;
    const uploadFile = vi
      .fn()
      .mockImplementationOnce(async (file: File) => makeDetail(20, file.name))
      .mockImplementationOnce(
        (_file: File, _companions: File[], options?: { signal: AbortSignal }) => {
          capturedSignal = options?.signal;
          return new Promise<DrawingDetailDto>((res) => {
            resolveInFlight = res;
          });
        },
      );
    const discardStagedDrawing = vi.fn(async () => {});

    const wrapper = mount(UploadDrawingDialog, {
      props: {
        open: true,
        uploadFile,
        discardStagedDrawing,
      },
    });

    const f1 = new File(['0\nEOF\n'], 'first-staged.dxf', { type: 'application/dxf' });
    const f2 = new File(['0\nEOF\n'], 'inflight-staged.dxf', { type: 'application/dxf' });
    const fileInput = wrapper.get('[data-testid="upload-dialog-file-input"]');
    Object.defineProperty(fileInput.element, 'files', { value: [f1, f2], configurable: true });
    await fileInput.trigger('change');

    await vi.waitFor(() => {
      expect(uploadFile).toHaveBeenCalledTimes(2);
      expect(wrapper.get('[data-testid="upload-file-queue"]').text()).toContain('解析完成');
    });

    // Header close button MUST NOT be disabled even mid-upload!
    const closeBtn = wrapper.get('[data-testid="btn-close-upload-dialog"]').element as HTMLButtonElement;
    expect(closeBtn.disabled).toBe(false);

    // Click 取消 mid-upload -> aborts f2, deletes f1 (doc-stitch-20), emits close
    await wrapper.get('[data-testid="btn-cancel-upload"]').trigger('click');
    expect(capturedSignal?.aborted).toBe(true);
    expect(discardStagedDrawing).toHaveBeenCalledWith('doc-stitch-20');
    expect(wrapper.emitted('close')).toHaveLength(1);
    expect(wrapper.emitted('confirm')).toBeUndefined();

    // If f2 resolves late after cancel, it is ALSO rolled back!
    resolveInFlight(makeDetail(21, 'inflight-staged.dxf'));
    await vi.waitFor(() => {
      expect(discardStagedDrawing).toHaveBeenCalledWith('doc-stitch-21');
    });

    wrapper.unmount();
  });

  it('attaches companion rasters dropped after CAD finishes and degrades gracefully when generateThumbnail throws', async () => {
    const pngHeader = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0]);
    const rasterFile = new File([pngHeader], 'late-ref.png', { type: 'image/png' });
    const cadFile = new File(['0\nEOF\n'], 'plan-needs-ref.dxf', { type: 'application/dxf' });

    const uploadFile = vi.fn(async (file: File) => makeDetail(30, file.name));
    const uploadCompanionImages = vi.fn(async (docId: string) => ({
      ...makeDetail(30, cadFile.name),
      docId,
      rasterBindings: { 'late-ref.png': 'hash-1' },
    }));
    const generateThumbnail = vi
      .fn()
      .mockRejectedValueOnce(new Error('WebGL unavailable in jsdom'))
      .mockResolvedValueOnce('data:image/png;base64,REFRESHED');

    const wrapper = mount(UploadDrawingDialog, {
      props: {
        open: true,
        uploadFile,
        uploadCompanionImages,
        generateThumbnail,
      },
    });

    const fileInput = wrapper.get('[data-testid="upload-dialog-file-input"]');
    Object.defineProperty(fileInput.element, 'files', { value: [cadFile], configurable: true });
    await fileInput.trigger('change');

    // First generateThumbnail throws -> upload STILL completes gracefully as 解析完成!
    await vi.waitFor(() => {
      expect(wrapper.get('[data-testid="upload-file-queue"]').text()).toContain('解析完成');
      expect(
        (wrapper.get('[data-testid="btn-confirm-upload"]').element as HTMLButtonElement).disabled,
      ).toBe(false);
    });

    // Now drop companion raster alone -> attaches to staged CAD doc-stitch-30 and refreshes thumbnail!
    Object.defineProperty(fileInput.element, 'files', { value: [rasterFile], configurable: true });
    await fileInput.trigger('change');

    await vi.waitFor(() => {
      expect(uploadCompanionImages).toHaveBeenCalledTimes(1);
      expect(uploadCompanionImages.mock.calls[0]?.[0]).toBe('doc-stitch-30');
      expect(generateThumbnail).toHaveBeenCalledTimes(2);
      expect(
        (wrapper.get('[data-testid="btn-confirm-upload"]').element as HTMLButtonElement).disabled,
      ).toBe(false);
    });

    await wrapper.get('[data-testid="btn-confirm-upload"]').trigger('click');
    expect(wrapper.emitted('confirm')?.[0]?.[0]).toEqual([
      {
        detail: expect.objectContaining({
          docId: 'doc-stitch-30',
          rasterBindings: { 'late-ref.png': 'hash-1' },
        }),
        thumbnailDataUrl: 'data:image/png;base64,REFRESHED',
      },
    ]);

    wrapper.unmount();
  });

  it('picks preferred Model layout and resolves session-over-persisted thumbnail precedence', () => {
    const paper = {
      layoutId: 'lay-paper',
      layoutIndex: 0,
      name: 'Layout1',
      isPaper: true,
      primCount: 10,
      xcfRawLen: 64,
      xcfStoredLen: 64,
      etag: 'e1',
      xcfUrl: '/xcf/paper',
    };
    const model = {
      layoutId: 'lay-model',
      layoutIndex: 1,
      name: 'Model',
      isPaper: false,
      primCount: 50,
      xcfRawLen: 128,
      xcfStoredLen: 128,
      etag: 'e2',
      xcfUrl: '/xcf/model',
    };
    expect(pickPreferredThumbnailLayout([paper, model])?.layoutId).toBe('lay-model');
    expect(pickPreferredThumbnailLayout([paper])?.layoutId).toBe('lay-paper');
    expect(pickPreferredThumbnailLayout([])).toBeNull();

    expect(
      resolveLibraryThumbnailSrc('doc-1', 'data:image/png;base64,LIVE', {
        'doc-1': 'blob:persisted-1',
      }),
    ).toBe('data:image/png;base64,LIVE');
    expect(
      resolveLibraryThumbnailSrc('doc-1', null, {
        'doc-1': 'blob:persisted-1',
      }),
    ).toBe('blob:persisted-1');
    expect(resolveLibraryThumbnailSrc('doc-2', null, {})).toBeNull();
  });

  it('loads persisted DrawingSummaryDto.thumbnailUrl via authenticated fetchDrawingThumbnailBlob into Object URLs and revokes on unmount', async () => {
    const authHeadersSeen: string[] = [];
    const createdUrls: string[] = [];
    const revokedUrls: string[] = [];
    const origCreate = URL.createObjectURL;
    const origRevoke = URL.revokeObjectURL;
    let urlSeq = 0;

    URL.createObjectURL = vi.fn(() => {
      const u = `blob:xcad-thumb-${++urlSeq}`;
      createdUrls.push(u);
      return u;
    });
    URL.revokeObjectURL = vi.fn((u: string) => {
      revokedUrls.push(u);
    });

    const client = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      authToken: 'secret-bearer-token',
      fetchImpl: async (input, init) => {
        const url = String(input);
        const headers = new Headers(init?.headers);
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
                docId: 'doc-cloud-thumb',
                title: 'persisted-preview.dwg',
                latestRevId: 'rev-1',
                createdAtMs: 1_700_000_000_000,
                updatedAtMs: 1_700_000_000_000,
                thumbnailUrl: '/api/v1/drawings/doc-cloud-thumb/thumbnail?v=0011223344556677',
              },
            ]),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.includes('/api/v1/drawings/doc-cloud-thumb/thumbnail')) {
          authHeadersSeen.push(headers.get('Authorization') ?? '');
          return new Response(new Uint8Array([0x89, 0x50, 0x4e, 0x47]), {
            status: 200,
            headers: { 'Content-Type': 'image/png' },
          });
        }
        return new Response('Not Found', { status: 404 });
      },
    });

    try {
      const wrapper = mount(App, { props: { client }, attachTo: document.body });
      await vi.waitFor(() => {
        const row = wrapper.find('[data-testid="library-row-doc-cloud-thumb"]');
        expect(row.exists()).toBe(true);
        const img = row.find('img');
        expect(img.exists()).toBe(true);
        expect(img.attributes('src')).toBe('blob:xcad-thumb-1');
      });
      expect(authHeadersSeen).toEqual(['Bearer secret-bearer-token']);
      expect(createdUrls).toEqual(['blob:xcad-thumb-1']);

      wrapper.unmount();
      expect(revokedUrls).toEqual(['blob:xcad-thumb-1']);
    } finally {
      URL.createObjectURL = origCreate;
      URL.revokeObjectURL = origRevoke;
      client.dispose();
    }
  });

  it('P1 #2 regression: pumps new session queue to 100% after cancel during non-abortable thumbnail work and immediate reopen', async () => {
    const pendingThumbResolvers: Array<(val: string | null) => void> = [];
    const uploadFile = vi.fn(async (file: File) => makeDetail(pendingThumbResolvers.length + 40, file.name));
    const generateThumbnail = vi.fn(
      (_detail: DrawingDetailDto, _signal: AbortSignal) =>
        new Promise<string | null>((res) => {
          pendingThumbResolvers.push(res);
        }),
    );
    const discardStagedDrawing = vi.fn(async () => {});

    const wrapper = mount(UploadDrawingDialog, {
      props: {
        open: true,
        uploadFile,
        generateThumbnail,
        discardStagedDrawing,
      },
    });

    // Saturate MAX_CONCURRENT_UPLOADS (2) with 2 files stuck inside non-abortable thumbnail work
    const f1 = new File(['0\nEOF\n'], 'old-1.dxf', { type: 'application/dxf' });
    const f2 = new File(['0\nEOF\n'], 'old-2.dxf', { type: 'application/dxf' });
    const fileInput = wrapper.get('[data-testid="upload-dialog-file-input"]');
    Object.defineProperty(fileInput.element, 'files', { value: [f1, f2], configurable: true });
    await fileInput.trigger('change');

    await vi.waitFor(() => {
      expect(generateThumbnail).toHaveBeenCalledTimes(2);
    });

    // Cancel and immediately reopen while both old workers are still occupying activeUploadWorkers
    await wrapper.get('[data-testid="btn-cancel-upload"]').trigger('click');
    await wrapper.setProps({ open: false });
    await wrapper.setProps({ open: true });

    // Drop a new file in the reopened session
    const f3 = new File(['0\nEOF\n'], 'reopened-sheet.dxf', { type: 'application/dxf' });
    Object.defineProperty(fileInput.element, 'files', { value: [f3], configurable: true });
    await fileInput.trigger('change');

    await vi.waitFor(() => {
      expect(wrapper.get('[data-testid="upload-file-queue"]').text()).toContain('reopened-sheet.dxf');
    });

    // Release the 2 old workers -> MUST pump the new session's f3 instead of freezing at 0%!
    pendingThumbResolvers[0]?.('data:image/png;base64,OLD1');
    pendingThumbResolvers[1]?.('data:image/png;base64,OLD2');

    await vi.waitFor(() => {
      expect(uploadFile).toHaveBeenCalledTimes(3);
      expect(generateThumbnail).toHaveBeenCalledTimes(3);
    });
    pendingThumbResolvers[2]?.('data:image/png;base64,NEW3');

    await vi.waitFor(() => {
      expect(wrapper.get('[data-testid="upload-file-queue"]').text()).toContain('解析完成');
      expect(
        (wrapper.get('[data-testid="btn-confirm-upload"]').element as HTMLButtonElement).disabled,
      ).toBe(false);
    });

    wrapper.unmount();
  });

  it('P1 #3 regression: constrains modal height with scrollable body and shrink-0 header/footer without making closed dialog flex', async () => {
    const uploadFile = vi.fn(async (file: File) => makeDetail(50, file.name));
    const wrapper = mount(UploadDrawingDialog, {
      props: {
        open: false,
        uploadFile,
      },
    });

    const dialogEl = wrapper.get('[data-testid="upload-drawing-dialog"]');
    // Closed dialog must NOT have open attribute or unconditional display:flex class
    expect(dialogEl.attributes('open')).toBeUndefined();
    expect(dialogEl.classes()).not.toContain('flex');
    expect(dialogEl.classes()).toContain('max-h-[calc(100dvh-28px)]');

    await wrapper.setProps({ open: true });
    expect(dialogEl.attributes('open')).toBeDefined();

    const headerEl = wrapper.get('#upload-drawing-dialog-title').element.parentElement?.parentElement;
    expect(headerEl?.className).toContain('shrink-0');

    const bodyEl = wrapper.get('[data-testid="upload-dialog-body"]');
    expect(bodyEl.classes()).toContain('overflow-y-auto');
    expect(bodyEl.classes()).toContain('min-h-0');
    expect(bodyEl.classes()).toContain('flex-1');

    const footerEl = wrapper.get('[data-testid="upload-dialog-footer"]');
    expect(footerEl.classes()).toContain('shrink-0');

    wrapper.unmount();
  });

  it('PR #66 review regression: schedules companion rasters added while CAD is still uploading and blocks confirm until attached', async () => {
    let resolveCadUpload!: (detail: DrawingDetailDto) => void;
    const uploadFile = vi.fn(
      () =>
        new Promise<DrawingDetailDto>((res) => {
          resolveCadUpload = res;
        }),
    );
    const uploadCompanionImages = vi.fn(async (docId: string, files: File[]) => ({
      detail: {
        ...makeDetail(61, 'in-flight.dxf'),
        docId,
        rasterBindings: Object.fromEntries(
          files.map((f) => [f.name.toLowerCase(), '0123456789abcdef']),
        ),
      },
    }));
    const generateThumbnail = vi.fn(async () => 'data:image/png;base64,THUMB');

    const wrapper = mount(UploadDrawingDialog, {
      props: {
        open: true,
        uploadFile,
        uploadCompanionImages,
        generateThumbnail,
      },
    });

    const fileInput = wrapper.get('[data-testid="upload-dialog-file-input"]');
    const cadFile = new File(['0\nEOF\n'], 'in-flight.dxf', { type: 'application/dxf' });
    Object.defineProperty(fileInput.element, 'files', { value: [cadFile], configurable: true });
    await fileInput.trigger('change');

    await vi.waitFor(() => {
      expect(uploadFile).toHaveBeenCalledTimes(1);
    });

    // Drop companion PNG WHILE the CAD upload is still in-flight (`doneCadEntries` is empty)
    const pngHeader = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0]);
    const pngFile = new File([pngHeader], 'site-map.png', {
      type: 'image/png',
    });
    Object.defineProperty(fileInput.element, 'files', { value: [pngFile], configurable: true });
    await fileInput.trigger('change');

    await vi.waitFor(() => {
      expect(wrapper.get('[data-testid="upload-file-queue"]').text()).toContain('site-map.png');
    });

    // Resolve the CAD upload -> MUST automatically schedule uploadCompanionImages for site-map.png!
    resolveCadUpload(makeDetail(61, 'in-flight.dxf'));

    await vi.waitFor(() => {
      expect(uploadCompanionImages).toHaveBeenCalledTimes(1);
      expect(uploadCompanionImages.mock.calls[0]?.[0]).toBe('doc-stitch-61');
      expect((uploadCompanionImages.mock.calls[0]?.[1] as File[])[0]?.name).toBe('site-map.png');
      // Thumbnail generated initially + refreshed after companion attachment
      expect(generateThumbnail).toHaveBeenCalledTimes(2);
      expect(
        (wrapper.get('[data-testid="btn-confirm-upload"]').element as HTMLButtonElement).disabled,
      ).toBe(false);
    });

    wrapper.unmount();
  });

  it('PR #66 review regression: removing one raster from an in-flight shared attachment reschedules and settles surviving rasters', async () => {
    const uploadFile = vi.fn(async (file: File) => makeDetail(62, file.name));
    const companionCalls: Array<{ files: string[]; signal?: AbortSignal }> = [];
    let firstBatchResolve!: (val: { detail: DrawingDetailDto }) => void;

    const uploadCompanionImages = vi.fn(
      (docId: string, files: File[], _revId?: string, signal?: AbortSignal) => {
        companionCalls.push({ files: files.map((f) => f.name), ...(signal ? { signal } : {}) });
        if (companionCalls.length === 1) {
          return new Promise<{ detail: DrawingDetailDto }>((res, rej) => {
            firstBatchResolve = res;
            signal?.addEventListener(
              'abort',
              () => {
                const err = new Error('aborted');
                err.name = 'AbortError';
                rej(err);
              },
              { once: true },
            );
          });
        }
        return Promise.resolve({
          detail: {
            ...makeDetail(62, 'base.dxf'),
            docId,
            rasterBindings: Object.fromEntries(
              files.map((f) => [f.name.toLowerCase(), 'fedcba9876543210']),
            ),
          },
        });
      },
    );

    const wrapper = mount(UploadDrawingDialog, {
      props: {
        open: true,
        uploadFile,
        uploadCompanionImages,
      },
    });
    void firstBatchResolve;

    const fileInput = wrapper.get('[data-testid="upload-dialog-file-input"]');
    const cadFile = new File(['0\nEOF\n'], 'base.dxf', { type: 'application/dxf' });
    Object.defineProperty(fileInput.element, 'files', { value: [cadFile], configurable: true });
    await fileInput.trigger('change');

    await vi.waitFor(() => {
      expect(
        (wrapper.get('[data-testid="btn-confirm-upload"]').element as HTMLButtonElement).disabled,
      ).toBe(false);
    });

    // Add two companion rasters P and Q together -> shared attachment starts
    const pngHeader = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0]);
    const rasterP = new File([pngHeader], 'raster-p.png', { type: 'image/png' });
    const rasterQ = new File([pngHeader], 'raster-q.png', { type: 'image/png' });
    Object.defineProperty(fileInput.element, 'files', {
      value: [rasterP, rasterQ],
      configurable: true,
    });
    await fileInput.trigger('change');

    await vi.waitFor(() => {
      expect(companionCalls.length).toBe(1);
      expect(companionCalls[0]?.files).toEqual(['raster-p.png', 'raster-q.png']);
      expect(
        (wrapper.get('[data-testid="btn-confirm-upload"]').element as HTMLButtonElement).disabled,
      ).toBe(true);
    });

    // Click remove (×) on raster P (row index 1; row 0 is base.dxf)
    const removeBtns = wrapper.findAll('[data-testid^="upload-remove-"]');
    expect(removeBtns.length).toBe(3);
    await removeBtns[1]!.trigger('click');

    // Surviving raster Q MUST be rescheduled and settle to done, re-enabling Confirm!
    await vi.waitFor(() => {
      expect(companionCalls.length).toBe(2);
      expect(companionCalls[1]?.files).toEqual(['raster-q.png']);
      expect(
        (wrapper.get('[data-testid="btn-confirm-upload"]').element as HTMLButtonElement).disabled,
      ).toBe(false);
    });
    expect(wrapper.get('[data-testid="upload-file-queue"]').text()).not.toContain('raster-p.png');
    expect(wrapper.get('[data-testid="upload-file-queue"]').text()).toContain('raster-q.png');

    wrapper.unmount();
  });

  it('PR #66 review regression: retains rollback ownership when initial DELETE fails and retries on dialog cancel', async () => {
    const uploadFile = vi.fn(async (file: File) => makeDetail(63, file.name));
    let attempt = 0;
    const discardStagedDrawing = vi.fn(async () => {
      attempt += 1;
      if (attempt === 1) {
        throw new Error('HTTP 503 temporary server failure');
      }
    });

    const wrapper = mount(UploadDrawingDialog, {
      props: {
        open: true,
        uploadFile,
        discardStagedDrawing,
      },
    });

    const fileInput = wrapper.get('[data-testid="upload-dialog-file-input"]');
    const cadFile = new File(['0\nEOF\n'], 'retry-delete.dxf', { type: 'application/dxf' });
    Object.defineProperty(fileInput.element, 'files', { value: [cadFile], configurable: true });
    await fileInput.trigger('change');

    await vi.waitFor(() => {
      expect(
        (wrapper.get('[data-testid="btn-confirm-upload"]').element as HTMLButtonElement).disabled,
      ).toBe(false);
    });

    // First single-item remove fails DELETE with 503
    await wrapper.get('[data-testid^="upload-remove-"]').trigger('click');
    await vi.waitFor(() => {
      expect(discardStagedDrawing).toHaveBeenCalledTimes(1);
    });

    // Cancelling the dialog MUST retry DELETE for doc-stitch-63 because the first attempt failed!
    await wrapper.get('[data-testid="btn-cancel-upload"]').trigger('click');
    await vi.waitFor(() => {
      expect(discardStagedDrawing).toHaveBeenCalledTimes(2);
      expect(discardStagedDrawing).toHaveBeenLastCalledWith('doc-stitch-63');
    });

    wrapper.unmount();
  });

  it('PR #66 review regression: rolls back both staged and late in-flight drawings across embed tenant switch using original tenant credentials', async () => {
    let postSeq = 0;
    let resolveSecondPost!: (res: Response) => void;
    const deletedDocs: Array<{ docId: string; authHeader: string }> = [];

    const client = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      authToken: 'token-tenant-a',
      fetchImpl: async (input, init) => {
        const url = String(input);
        const headers = new Headers(init?.headers);
        const auth = headers.get('Authorization') ?? '';

        if (url.endsWith('/api/v1/health')) {
          return new Response(
            JSON.stringify({ status: 'ok', engine: 'xcad', xcfVersion: 1 }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/session')) {
          const isB = auth.includes('token-tenant-b');
          return new Response(
            JSON.stringify({
              authMode: 'jwt',
              userSub: isB ? 'sub-tenant-b' : 'sub-tenant-a',
              userName: isB ? 'Tenant B' : 'Tenant A',
              roleLabel: null,
              capabilities: ['drawing:read', 'drawing:upload', 'drawing:delete'],
              docScope: isB ? 'scope-b' : 'scope-a',
              embedAllowedOrigins: [window.location.origin],
            }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/drawings') && init?.method === 'POST') {
          postSeq += 1;
          if (postSeq === 1) {
            return new Response(JSON.stringify(makeDetail(701, 'tenant-a-staged.dxf')), {
              status: 201,
              headers: { 'Content-Type': 'application/json' },
            });
          }
          return new Promise<Response>((res) => {
            resolveSecondPost = res;
          });
        }
        if (init?.method === 'DELETE' && url.includes('/api/v1/drawings/')) {
          const docId = decodeURIComponent(url.split('/api/v1/drawings/')[1] ?? '');
          deletedDocs.push({ docId, authHeader: auth });
          return new Response(null, { status: 204 });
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
      await wrapper.get('[data-testid="btn-add-drawing"]').trigger('click');
      const uploadInput = wrapper.get('[data-testid="upload-dialog-file-input"]');
      const cad1 = new File(['0\nEOF\n'], 'tenant-a-staged.dxf', { type: 'application/dxf' });
      const cad2 = new File(['0\nEOF\n'], 'tenant-a-inflight.dxf', { type: 'application/dxf' });
      Object.defineProperty(uploadInput.element, 'files', {
        value: [cad1, cad2],
        configurable: true,
      });
      await uploadInput.trigger('change');

      // Wait until cad1 finishes staging (`doc-stitch-701`) and cad2 (`postSeq === 2`) is in-flight
      await vi.waitFor(() => {
        expect(postSeq).toBe(2);
        expect(wrapper.get('[data-testid="upload-file-queue"]').text()).toContain('解析完成');
      });

      // Switch embed session to Tenant B (`token-tenant-b`)
      window.dispatchEvent(
        new MessageEvent('message', {
          origin: window.location.origin,
          source: window,
          data: {
            type: 'xcad:init',
            requestId: 'embed-switch-pr66',
            payload: { bearerToken: 'token-tenant-b' },
          },
        }),
      );

      // Staged doc-stitch-701 MUST be rolled back using Tenant A's credentials!
      await vi.waitFor(() => {
        expect(deletedDocs).toContainEqual({
          docId: 'doc-stitch-701',
          authHeader: 'Bearer token-tenant-a',
        });
      });

      // Resolve Tenant A's late in-flight POST -> doc-stitch-702 MUST also be rolled back using Tenant A's credentials!
      resolveSecondPost(
        new Response(JSON.stringify(makeDetail(702, 'tenant-a-inflight.dxf')), {
          status: 201,
          headers: { 'Content-Type': 'application/json' },
        }),
      );

      await vi.waitFor(() => {
        expect(deletedDocs).toContainEqual({
          docId: 'doc-stitch-702',
          authHeader: 'Bearer token-tenant-a',
        });
      });
      // Never used Tenant B's token for Tenant A's rollback
      expect(deletedDocs.some((d) => d.authHeader.includes('token-tenant-b'))).toBe(false);
    } finally {
      wrapper.unmount();
      client.dispose();
    }
  });
});
