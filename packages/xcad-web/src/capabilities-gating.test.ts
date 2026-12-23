import { flushPromises, mount } from '@vue/test-utils';
import {
  ALL_WORKBENCH_CAPABILITIES,
  XCadClient,
  createLocalAnnotation,
  type AnnotationItem,
  type BookmarkItem,
  type XCadCapability,
} from '@xcad/sdk';
import { describe, expect, it, vi } from 'vitest';
import App from './App.vue';
import AppTopbar from './components/AppTopbar.vue';
import BookmarkPanel from './components/BookmarkPanel.vue';
import DrawingLibraryView from './components/DrawingLibraryView.vue';
import MarkupListPanel from './components/MarkupListPanel.vue';
import MarkupToolSubPanel from './components/MarkupToolSubPanel.vue';
import ReviewerIdentityCapsule from './components/ReviewerIdentityCapsule.vue';
import type { LibraryDrawingItem } from './lib/drawing-library-store';
import { SnapshotBlobLruCache } from './snapshot-blob-cache';

function makeStubClientWithCapabilities(
  capabilities: readonly XCadCapability[],
  options: { authMode?: 'open' | 'bearer'; roleLabel?: string | null; userSub?: string } = {},
): XCadClient {
  return {
    isDisposed: () => false,
    dispose: vi.fn(),
    getBaseUrl: () => 'http://127.0.0.1:8090',
    getAuthToken: () => undefined,
    setUserIdentity: vi.fn(),
    getCoreHandshake: vi.fn(async () => 'XCF1:v1'),
    checkServerHealth: vi.fn(async () => ({ status: 'ok', engine: 'xcad-server', xcfVersion: 1 })),
    getEmbedConfig: vi.fn(async () => ({
      authMode: options.authMode ?? 'bearer',
      watermarkEnforced: false,
      embedAllowedOrigins: [],
    })),
    getSession: vi.fn(async () => ({
      authMode: options.authMode ?? 'bearer',
      userSub: options.userSub ?? 'u-cap-1',
      userName: '测试用户',
      roleLabel: options.roleLabel ?? null,
      capabilities: [...capabilities],
      watermarkEnforced: false,
    })),
    listDrawings: vi.fn(async () => []),
    listRevisions: vi.fn(async () => []),
    listAnnotations: vi.fn(async () => []),
    listBookmarks: vi.fn(async () => []),
    fetchSnapshotBlob: vi.fn(async () => new Blob([new Uint8Array([0x89, 0x50])], { type: 'image/png' })),
    deleteDrawing: vi.fn(async () => undefined),
  } as unknown as XCadClient;
}

describe('Atomic 8+1 Capabilities UI Gating Matrix (@xcad/web)', () => {
  it('gates AppTopbar 添加图纸 on drawing:upload and 导出 on drawing:export independently', async () => {
    const baseProps = {
      activeView: 'workbench' as const,
      activeDrawingTitle: 'A-101.dwg',
      activeDrawingRevNo: 1,
      showWorkbenchTools: true,
      authMode: 'bearer' as const,
      userName: '陈工',
      roleLabel: null,
      userSub: 'u-1',
      peerCount: 0,
      connectionState: 'connected' as const,
    };

    const wrap = mount(AppTopbar, {
      props: { ...baseProps, canUploadDrawing: false, canExportDrawing: false },
    });
    expect(wrap.find('[data-testid="btn-export-print"]').exists()).toBe(false);
    expect(wrap.find('[data-testid="btn-layout-switcher"]').exists()).toBe(true);
    expect(wrap.find('[data-testid="btn-layer-manager"]').exists()).toBe(true);

    await wrap.setProps({ canExportDrawing: true });
    expect(wrap.find('[data-testid="btn-export-print"]').exists()).toBe(true);

    await wrap.setProps({ activeView: 'library', canUploadDrawing: false });
    expect(wrap.find('[data-testid="btn-add-drawing"]').exists()).toBe(false);

    await wrap.setProps({ canUploadDrawing: true });
    expect(wrap.find('[data-testid="btn-add-drawing"]').exists()).toBe(true);
    wrap.unmount();
  });

  it('gates DrawingLibraryView 添加图纸, 更新版本, 补传配图 on drawing:upload and 删除图纸 on drawing:delete independently', async () => {
    const item: LibraryDrawingItem = {
      docId: 'doc-cap-1',
      title: '结构首层平面.dwg',
      latestRevId: 'rev-1',
      revNo: 1,
      createdAtMs: 1_750_000_000_000,
      updatedAtMs: 1_750_000_000_000,
      fileSizeBytes: 2048,
      thumbnailDataUrl: null,
      layoutCount: 1,
      missingImages: ['missing.png'],
      isActive: false,
      isInSession: false,
      annotationCount: 0,
    };

    // Empty state hides 添加图纸 when canUploadDrawing=false
    const emptyWrap = mount(DrawingLibraryView, {
      props: { items: [], canUploadDrawing: false, canDeleteDrawing: false },
    });
    expect(emptyWrap.find('[data-testid="library-empty-open-btn"]').exists()).toBe(false);
    emptyWrap.unmount();

    // Item with neither upload nor delete nor in-session hides 补传配图 & more menu cleanly
    const readOnlyWrap = mount(DrawingLibraryView, {
      props: { items: [item], canUploadDrawing: false, canDeleteDrawing: false },
      attachTo: document.body,
    });
    expect(readOnlyWrap.find('[data-testid="library-missing-images-doc-cap-1"]').exists()).toBe(false);
    expect(readOnlyWrap.find('[data-testid="library-more-doc-cap-1"]').exists()).toBe(false);

    // Upload only: shows 补传配图 & 更新版本, hides 删除图纸
    await readOnlyWrap.setProps({ canUploadDrawing: true, canDeleteDrawing: false });
    expect(readOnlyWrap.find('[data-testid="library-missing-images-doc-cap-1"]').exists()).toBe(true);
    await readOnlyWrap.get('[data-testid="library-more-doc-cap-1"]').trigger('click');
    await flushPromises();
    expect(document.querySelector('[data-testid="library-update-version-doc-cap-1"]')).not.toBeNull();
    expect(document.querySelector('[data-testid="library-delete-drawing-doc-cap-1"]')).toBeNull();

    // Delete only: hides 补传配图 & 更新版本, shows 删除图纸
    await readOnlyWrap.setProps({ canUploadDrawing: false, canDeleteDrawing: true });
    await flushPromises();
    expect(readOnlyWrap.find('[data-testid="library-missing-images-doc-cap-1"]').exists()).toBe(false);
    expect(document.querySelector('[data-testid="library-update-version-doc-cap-1"]')).toBeNull();
    expect(document.querySelector('[data-testid="library-delete-drawing-doc-cap-1"]')).not.toBeNull();
    readOnlyWrap.unmount();
  });

  it('gates BookmarkPanel create input, rename, and delete on bookmark:manage while preserving click-to-jump', async () => {
    const bm: BookmarkItem = {
      bookmarkId: 'bm-cap-1',
      docId: 'doc-1',
      layoutName: 'Model',
      title: '地下室机房',
      bboxWcs: [0, 0, 100, 100],
      authorName: '王工',
      createdAtMs: 100,
    };

    const wrap = mount(BookmarkPanel, {
      props: { open: true, bookmarks: [bm], canManageBookmarks: false },
    });
    expect(wrap.find('[data-testid="bookmark-title-input"]').exists()).toBe(false);
    expect(wrap.find('[data-testid="btn-save-bookmark"]').exists()).toBe(false);
    expect(wrap.find('[data-testid="btn-rename-bookmark-bm-cap-1"]').exists()).toBe(false);
    expect(wrap.find('[data-testid="btn-delete-bookmark-bm-cap-1"]').exists()).toBe(false);
    await wrap.get('[data-testid="bookmark-jump-bm-cap-1"]').trigger('click');
    expect(wrap.emitted('jump')?.[0]).toEqual([bm]);

    await wrap.setProps({ canManageBookmarks: true });
    expect(wrap.find('[data-testid="bookmark-title-input"]').exists()).toBe(true);
    expect(wrap.find('[data-testid="btn-rename-bookmark-bm-cap-1"]').exists()).toBe(true);
    expect(wrap.find('[data-testid="btn-delete-bookmark-bm-cap-1"]').exists()).toBe(true);
    wrap.unmount();
  });

  it('gates MarkupToolSubPanel on annotation:create and MarkupListPanel on annotation:reply vs annotation:manage (including 清空 bugfix)', async () => {
    const subWrap = mount(MarkupToolSubPanel, {
      props: {
        open: true,
        activeKind: 'rect',
        activeColor: 'red',
        activeLineWidth: 2,
        markupsVisible: true,
        ledgerOpen: false,
        itemCount: 1,
        canUndo: true,
        canRedo: true,
        canCreateAnnotation: false,
        stampPickerOpen: true,
        stampPreset: 'approved',
        stampCustomTitle: '',
        stampCustomAuthor: '',
        stampCustomDate: '',
      },
    });
    expect((subWrap.get('[data-testid="markup-tool-rect"]').element as HTMLButtonElement).disabled).toBe(true);
    expect(subWrap.find('[data-testid="stamp-picker-popover"]').exists()).toBe(false);
    expect((subWrap.get('[data-testid="btn-markup-toggle-visible"]').element as HTMLButtonElement).disabled).toBe(false);
    // History undo/redo buttons follow operation-specific canUndo/canRedo, not creation-only canCreateAnnotation
    expect((subWrap.get('[data-testid="btn-markup-undo"]').element as HTMLButtonElement).disabled).toBe(false);
    expect((subWrap.get('[data-testid="btn-markup-redo"]').element as HTMLButtonElement).disabled).toBe(false);
    subWrap.unmount();

    const ownAnn: AnnotationItem = createLocalAnnotation({
      annotationId: 'ann-own-cap',
      docId: 'doc-1',
      layoutName: 'Model',
      kind: 'rect',
      params: [0, 0, 10, 10],
      authorSub: 'u-self',
      authorName: '本人',
      authorRole: '',
    });
    const otherAnn: AnnotationItem = {
      ...createLocalAnnotation({
        annotationId: 'ann-other-cap',
        docId: 'doc-1',
        layoutName: 'Model',
        kind: 'rect',
        params: [20, 20, 40, 40],
        authorSub: 'u-other',
        authorName: '他人',
        authorRole: '',
      }),
      drift: {
        state: 'moved',
        targetRevId: 'rev-2',
        driftPending: false,
        suggestedDeltaWcs: [5, 0],
      },
    };
    const stubClient = makeStubClientWithCapabilities(['drawing:read']);
    const cache = new SnapshotBlobLruCache(4);

    // 1. Neither reply nor manage: hides 清空, reply input, status buttons, delete, reanchor
    const listWrap = mount(MarkupListPanel, {
      props: {
        open: true,
        items: [ownAnn, otherAnn],
        selectedId: 'ann-own-cap',
        canReplyAnnotation: false,
        canManageAnnotation: false,
        reviewerSub: 'u-self',
        client: stubClient,
        snapshotCache: cache,
        activeDocId: 'doc-1',
        activeRevNo: 1,
      },
    });
    expect(listWrap.find('[data-testid="btn-markup-clear-all"]').exists()).toBe(false);
    expect(listWrap.find('[data-testid="markup-reply-input-ann-own-cap"]').exists()).toBe(false);
    expect(listWrap.find('[data-testid="btn-delete-markup-ann-own-cap"]').exists()).toBe(false);
    expect(listWrap.find('[data-testid="btn-delete-markup-ann-other-cap"]').exists()).toBe(false);
    expect(listWrap.find('[data-testid="btn-reanchor-ann-other-cap"]').exists()).toBe(false);

    // 2. Reply only: shows reply input, 标记已改, and delete ONLY on own item; still hides 清空, 复核关闭, reanchor
    await listWrap.setProps({ canReplyAnnotation: true, canManageAnnotation: false });
    expect(listWrap.find('[data-testid="btn-markup-clear-all"]').exists()).toBe(false);
    expect(listWrap.find('[data-testid="markup-reply-input-ann-own-cap"]').exists()).toBe(true);
    expect(listWrap.find('[data-testid="btn-status-resolved-ann-own-cap"]').exists()).toBe(true);
    expect(listWrap.find('[data-testid="btn-status-closed-ann-own-cap"]').exists()).toBe(false);
    expect(listWrap.find('[data-testid="btn-delete-markup-ann-own-cap"]').exists()).toBe(true);
    expect(listWrap.find('[data-testid="btn-delete-markup-ann-other-cap"]').exists()).toBe(false);
    expect(listWrap.find('[data-testid="btn-reanchor-ann-other-cap"]').exists()).toBe(false);

    // 3. Manage granted: shows 清空, 复核关闭, reanchor, and delete on other user's item
    await listWrap.setProps({ canManageAnnotation: true });
    expect(listWrap.find('[data-testid="btn-markup-clear-all"]').exists()).toBe(true);
    expect(listWrap.find('[data-testid="btn-status-closed-ann-own-cap"]').exists()).toBe(true);
    expect(listWrap.find('[data-testid="btn-delete-markup-ann-other-cap"]').exists()).toBe(true);
    expect(listWrap.find('[data-testid="btn-reanchor-ann-other-cap"]').exists()).toBe(true);

    listWrap.unmount();
    cache.dispose();
  });

  it('hides empty roleLabel badge in ReviewerIdentityCapsule and wires session capabilities end-to-end in App.vue', async () => {
    const capWrap = mount(ReviewerIdentityCapsule, {
      props: {
        authMode: 'bearer',
        userName: '匿名访客',
        roleLabel: null,
        userSub: 'u-nolabel',
        peerCount: 0,
        connectionState: 'disconnected',
      },
      attachTo: document.body,
    });
    await capWrap.get('[data-testid="reviewer-identity-locked"]').trigger('click');
    await flushPromises();
    expect(capWrap.find('[data-testid="reviewer-identity-role"]').exists()).toBe(false);
    capWrap.unmount();

    // App.vue with drawing:read ONLY hides empty-open-btn and library btn-add-drawing
    const readOnlyClient = makeStubClientWithCapabilities(['drawing:read'], { authMode: 'bearer' });
    const appWrap = mount(App, {
      props: { client: readOnlyClient, initialView: 'workbench' },
      attachTo: document.body,
    });
    await flushPromises();
    expect(appWrap.find('[data-testid="empty-open-btn"]').exists()).toBe(false);
    await appWrap.get('[data-testid="nav-tab-library"]').trigger('click');
    await flushPromises();
    expect(appWrap.find('[data-testid="btn-add-drawing"]').exists()).toBe(false);
    appWrap.unmount();

    // App.vue with ALL_WORKBENCH_CAPABILITIES shows both
    const fullClient = makeStubClientWithCapabilities(ALL_WORKBENCH_CAPABILITIES, { authMode: 'open' });
    const fullWrap = mount(App, {
      props: { client: fullClient, initialView: 'workbench' },
      attachTo: document.body,
    });
    await flushPromises();
    expect(fullWrap.find('[data-testid="empty-open-btn"]').exists()).toBe(true);
    fullWrap.unmount();
  });

  it('fails closed on pre-token Bearer bootstrap and enforces drawing:export + drawing:read revocation on embed bridge', async () => {
    // 1. Pre-token Bearer bootstrap: getEmbedConfig returns bearer, getSession rejects 401 -> UI fails closed (0 caps)
    let currentCaps: readonly XCadCapability[] = ['drawing:read'];
    const fetchedUrls: string[] = [];
    const bearerClient = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      fetchImpl: async (input, init) => {
        const url = String(input);
        fetchedUrls.push(`${init?.method ?? 'GET'} ${url} [${new Headers(init?.headers).get('Authorization') ?? ''}]`);
        const headers = new Headers(init?.headers);
        const auth = headers.get('Authorization') ?? '';
        if (url.endsWith('/api/v1/health')) {
          return new Response(
            JSON.stringify({ status: 'ok', engine: 'xcad', xcfVersion: 1 }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/embed/config')) {
          return new Response(
            JSON.stringify({
              authMode: 'bearer',
              watermarkEnforced: false,
              embedAllowedOrigins: [window.location.origin],
            }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.endsWith('/api/v1/session')) {
          if (!auth.startsWith('Bearer ')) {
            return new Response(JSON.stringify({ error: 'unauthorized' }), {
              status: 401,
              headers: { 'Content-Type': 'application/json' },
            });
          }
          return new Response(
            JSON.stringify({
              authMode: 'bearer',
              user: {
                sub: 'embed-user',
                displayName: '审图员',
                roleLabel: null,
                capabilities: [...currentCaps],
              },
              watermarkEnforced: false,
              docScope: null,
              embedAllowedOrigins: [window.location.origin],
            }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        return new Response(JSON.stringify([]), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      },
    });

    const appWrap = mount(App, {
      props: { client: bearerClient, initialView: 'workbench' },
      attachTo: document.body,
    });
    await flushPromises();
    // Before xcad:init delivers a token, upload/export controls MUST be hidden (fail-closed)
    expect(appWrap.find('[data-testid="empty-open-btn"]').exists()).toBe(false);
    await appWrap.get('[data-testid="nav-tab-library"]').trigger('click');
    await flushPromises();
    expect(appWrap.find('[data-testid="btn-add-drawing"]').exists()).toBe(false);

    // 2. Deliver xcad:init with drawing:read ONLY (no drawing:export) and invoke xcad:captureViewport
    const responses: Array<Record<string, unknown>> = [];
    const origParentDesc = Object.getOwnPropertyDescriptor(window, 'parent');
    const fakeParent = {
      postMessage: (msg: unknown) => {
        if (msg && typeof msg === 'object') {
          responses.push(msg as Record<string, unknown>);
        }
      },
    } as unknown as Window;
    Object.defineProperty(window, 'parent', { value: fakeParent, configurable: true });

    try {
      window.dispatchEvent(
        new MessageEvent('message', {
          origin: window.location.origin,
          source: fakeParent,
          data: {
            type: 'xcad:init',
            requestId: 'req-init-1',
            payload: { bearerToken: 'tok-read-only' },
          },
        }),
      );
      await vi.waitFor(() => {
        expect(fetchedUrls.some((u) => u.includes('/api/v1/session') && u.includes('tok-read-only'))).toBe(true);
        expect(responses).toContainEqual(
          expect.objectContaining({ requestId: 'req-init-1', ok: true }),
        );
      });

      window.dispatchEvent(
        new MessageEvent('message', {
          origin: window.location.origin,
          source: fakeParent,
          data: {
            type: 'xcad:captureViewport',
            requestId: 'req-cap-1',
            payload: {},
          },
        }),
      );
      await vi.waitFor(() => {
        expect(responses).toContainEqual(expect.objectContaining({ requestId: 'req-cap-1' }));
      });
      const capResp = responses.find((r) => r.requestId === 'req-cap-1');
      expect(capResp?.ok).toBe(false);
      expect(String(capResp?.error ?? '')).toContain('drawing:export');

      // 3. Swap to token with drawing:read REVOKED (same sub & docScope) -> succeeds and keeps UI fail-closed
      currentCaps = [];
      window.dispatchEvent(
        new MessageEvent('message', {
          origin: window.location.origin,
          source: fakeParent,
          data: {
            type: 'xcad:init',
            requestId: 'req-init-2',
            payload: { bearerToken: 'tok-no-read' },
          },
        }),
      );
      await vi.waitFor(() => {
        expect(responses).toContainEqual(
          expect.objectContaining({ requestId: 'req-init-2', ok: true }),
        );
      });
      expect(appWrap.find('[data-testid="btn-add-drawing"]').exists()).toBe(false);
    } finally {
      if (origParentDesc) {
        Object.defineProperty(window, 'parent', origParentDesc);
      }
      appWrap.unmount();
      bearerClient.dispose();
    }
  });
});
