import {
  AnnotationConflictError,
  DEFAULT_MARKUP_STYLE,
  MarkupSessionManager,
  type AnnotationItem,
  type CadCamera,
  type DrawingDetailDto,
  type RevisionSummaryDto,
  type XCadClient,
} from '@xcad/sdk';
import { flushPromises, mount } from '@vue/test-utils';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import App from './App.vue';
import MarkupListPanel from './components/MarkupListPanel.vue';
import ReviewerIdentityCapsule from './components/ReviewerIdentityCapsule.vue';
import RevisionHistoryPopover from './components/RevisionHistoryPopover.vue';
import { drawMarkupOverlay } from './markup-overlay';
import { SnapshotBlobLruCache } from './snapshot-blob-cache';

function makeAnnotation(overrides: Partial<AnnotationItem> = {}): AnnotationItem {
  return {
    annotationId: 'ann-1',
    docId: 'doc-1',
    createdRevId: 'rev-1',
    anchoredRevId: 'rev-1',
    layoutName: 'Model',
    kind: 'rev-cloud-rect',
    anchor: {
      mode: 'entity',
      entityHandleHex: '0000000000001a2b',
      viewportId: 0,
      entityGeomHash32: 42,
      entityBboxWcs: [0, 0, 100, 100],
      anchorWcs: [50, 50],
    },
    geometry: { params: [4, 10, 10, 90, 90] },
    style: { ...DEFAULT_MARKUP_STYLE },
    contentText: '核对柱截面尺寸',
    status: 'open',
    severity: 'major',
    assignee: '李设计',
    authorSub: 'rev-sub-1',
    authorName: '王校审',
    authorRole: 'reviewer',
    snapshotHashHex: '0123456789abcdef',
    itemRev: 1,
    createdAtMs: 1000,
    updatedAtMs: 1000,
    replies: [],
    drift: {
      state: 'intact',
      targetRevId: 'rev-2',
      driftPending: false,
    },
    ...overrides,
  };
}

describe('SnapshotBlobLruCache (authenticated vol=3 thumbnail lifecycle)', () => {
  const createdUrls: string[] = [];
  const revokedUrls: string[] = [];
  const origCreate = URL.createObjectURL;
  const origRevoke = URL.revokeObjectURL;

  beforeEach(() => {
    createdUrls.length = 0;
    revokedUrls.length = 0;
    let seq = 0;
    URL.createObjectURL = vi.fn(() => {
      const u = `blob:xcad-test-${++seq}`;
      createdUrls.push(u);
      return u;
    });
    URL.revokeObjectURL = vi.fn((url: string) => {
      revokedUrls.push(url);
    });
  });

  afterEach(() => {
    URL.createObjectURL = origCreate;
    URL.revokeObjectURL = origRevoke;
  });

  it('fetches via client.fetchSnapshotBlob, enforces LRU eviction, and revokes per-document on close', async () => {
    const fetchSpy = vi.fn(async () => new Blob([new Uint8Array([0x89, 0x50, 0x4e, 0x47])], { type: 'image/png' }));
    const stubClient = {
      isDisposed: () => false,
      fetchSnapshotBlob: fetchSpy,
    };

    const cache = new SnapshotBlobLruCache(4);
    const u1 = await cache.getOrFetch(stubClient, 'doc-A', '0000000000000001');
    expect(u1).toBe('blob:xcad-test-1');
    // Cached hit does not refetch
    const u1Again = await cache.getOrFetch(stubClient, 'doc-A', '0000000000000001');
    expect(u1Again).toBe(u1);
    expect(fetchSpy).toHaveBeenCalledTimes(1);

    await cache.getOrFetch(stubClient, 'doc-A', '0000000000000002');
    await cache.getOrFetch(stubClient, 'doc-B', '0000000000000003');
    await cache.getOrFetch(stubClient, 'doc-B', '0000000000000004');
    // 5th distinct entry evicts oldest (u1)
    await cache.getOrFetch(stubClient, 'doc-B', '0000000000000005');
    expect(cache.size()).toBe(4);
    expect(revokedUrls).toContain('blob:xcad-test-1');

    // Revoking doc-A clears remaining doc-A URL (u2) while keeping doc-B URLs alive
    cache.revokeDoc('doc-A');
    expect(revokedUrls).toContain('blob:xcad-test-2');
    expect(cache.size()).toBe(3);

    cache.dispose();
    expect(cache.size()).toBe(0);
    expect(revokedUrls.length).toBe(5);
  });

  it('drops in-flight snapshot fetches that resolve after revokeDoc or dispose without leaking blob URLs', async () => {
    let resolveBlobA!: (b: Blob) => void;
    let resolveBlobB!: (b: Blob) => void;
    const fetchSpy = vi.fn((docId: string) => {
      return new Promise<Blob>((resolve) => {
        if (docId === 'doc-A') resolveBlobA = resolve;
        else resolveBlobB = resolve;
      });
    });
    const stubClient = { isDisposed: () => false, fetchSnapshotBlob: fetchSpy };
    const cache = new SnapshotBlobLruCache(4);

    const pA = cache.getOrFetch(stubClient, 'doc-A', 'hash-a');
    cache.revokeDoc('doc-A');
    resolveBlobA(new Blob([new Uint8Array([1, 2, 3])], { type: 'image/png' }));
    expect(await pA).toBeNull();
    expect(createdUrls.length).toBe(0);
    expect(cache.size()).toBe(0);

    const pB = cache.getOrFetch(stubClient, 'doc-B', 'hash-b');
    cache.dispose();
    resolveBlobB(new Blob([new Uint8Array([4, 5, 6])], { type: 'image/png' }));
    expect(await pB).toBeNull();
    expect(createdUrls.length).toBe(0);
    expect(cache.size()).toBe(0);
  });
});

describe('ReviewerIdentityCapsule.vue (Open vs Bearer dual-mode)', () => {
  it('renders pure read-only card in Open mode with numeric slot avatar and conditional collab badge', async () => {
    const wrapper = mount(ReviewerIdentityCapsule, {
      props: {
        authMode: 'open',
        userName: '演示用户 1',
        avatarText: '1',
        roleLabel: null,
        peerCount: 1,
        connectionState: 'connected',
        inCollabRoom: true,
      },
      attachTo: document.body,
    });
    try {
      expect(wrapper.get('[data-testid="reviewer-avatar-initial"]').text()).toBe('1');
      expect(wrapper.get('[data-testid="btn-reviewer-identity"]').attributes('aria-label')).toContain(
        '演示用户 1',
      );

      await wrapper.get('[data-testid="btn-reviewer-identity"]').trigger('click');
      await flushPromises();
      const popover = document.body.querySelector('[data-testid="reviewer-identity-popover"]');
      expect(popover).not.toBeNull();
      expect(
        popover?.querySelector('[data-testid="reviewer-connection-badge"]')?.textContent?.trim(),
      ).toContain('2 在线');
      expect(popover?.querySelector('[data-testid="reviewer-identity-name"]')?.textContent?.trim()).toBe(
        '演示用户 1',
      );
      expect(popover?.querySelector('input')).toBeNull();
      expect(popover?.querySelector('[data-testid="btn-apply-identity"]')).toBeNull();
      expect(popover?.querySelector('[data-testid="identity-role-designer"]')).toBeNull();
    } finally {
      wrapper.unmount();
    }
  });

  it('displays locked read-only identity avatar & popover in Bearer mode with optional roleLabel', async () => {
    const wrapper = mount(ReviewerIdentityCapsule, {
      props: {
        authMode: 'bearer',
        userName: '张总工',
        roleLabel: '结构总工',
        peerCount: 0,
        connectionState: 'connected',
        inCollabRoom: true,
      },
      attachTo: document.body,
    });
    try {
      const lockedTrigger = wrapper.get('[data-testid="reviewer-identity-locked"]');
      expect(wrapper.find('[data-testid="btn-reviewer-identity"]').exists()).toBe(false);
      expect(lockedTrigger.get('[data-testid="reviewer-avatar-initial"]').text()).toBe('张');

      await lockedTrigger.trigger('click');
      await flushPromises();
      const popover = document.body.querySelector('[data-testid="reviewer-identity-popover"]');
      expect(popover).not.toBeNull();
      expect(popover?.querySelector('input')).toBeNull();
      expect(popover?.querySelector('[data-testid="reviewer-identity-name"]')?.textContent?.trim()).toBe(
        '张总工',
      );
      expect(popover?.querySelector('[data-testid="reviewer-identity-role"]')?.textContent?.trim()).toBe(
        '结构总工',
      );
      expect(popover?.querySelector('[data-testid="reviewer-session-id"]')).toBeNull();
    } finally {
      wrapper.unmount();
    }
  });
});

describe('MarkupListPanel.vue (filters, auth Blob snapshots, role transitions & 5-state drift)', () => {
  const origCreate = URL.createObjectURL;
  const origRevoke = URL.revokeObjectURL;

  beforeEach(() => {
    URL.createObjectURL = vi.fn(() => 'blob:xcad-snap-preview');
    URL.revokeObjectURL = vi.fn();
  });

  afterEach(() => {
    URL.createObjectURL = origCreate;
    URL.revokeObjectURL = origRevoke;
  });

  it('filters by status/severity/drift/assignee, loads authenticated Blob snapshot, gates role transitions, and triggers moved reanchor', async () => {
    const fetchSnapshotBlob = vi.fn(
      async () => new Blob([new Uint8Array([0x89, 0x50, 0x4e, 0x47])], { type: 'image/png' }),
    );
    const stubClient = {
      isDisposed: () => false,
      fetchSnapshotBlob,
    } as unknown as XCadClient;
    const cache = new SnapshotBlobLruCache(16);

    const movedAnn = makeAnnotation({
      annotationId: 'ann-moved',
      contentText: '门洞平移待跟随',
      status: 'open',
      severity: 'major',
      assignee: '李设计',
      drift: {
        state: 'moved',
        targetRevId: 'rev-2',
        driftPending: false,
        suggestedDeltaWcs: [50, 0],
        currentBboxWcs: [50, 0, 150, 100],
      },
    });
    const reshapedAnn = makeAnnotation({
      annotationId: 'ann-reshaped',
      contentText: '文字管径已变更',
      status: 'resolved',
      severity: 'critical',
      assignee: '陈机电',
      drift: {
        state: 'reshaped',
        targetRevId: 'rev-2',
        driftPending: false,
      },
    });

    const wrapper = mount(MarkupListPanel, {
      props: {
        open: true,
        items: [movedAnn, reshapedAnn],
        selectedId: 'ann-moved',
        canReplyAnnotation: true,
        canManageAnnotation: false,
        reviewerSub: 'rev-sub-1',
        client: stubClient,
        snapshotCache: cache,
        activeDocId: 'doc-1',
        activeRevNo: 2,
      },
    });

    await flushPromises();
    expect(fetchSnapshotBlob).toHaveBeenCalledWith('doc-1', '0123456789abcdef');
    const img = wrapper.get('[data-testid="markup-snapshot-img-ann-moved"]');
    expect(img.attributes('src')).toBe('blob:xcad-snap-preview');

    // Reply-only session sees "标记已改", does NOT see manage-only "复核关闭" / "驳回重开" / "一键跟随吸附" / "清空"
    expect(wrapper.find('[data-testid="btn-status-resolved-ann-moved"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="btn-status-closed-ann-moved"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="btn-markup-clear-all"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="btn-reanchor-ann-moved"]').exists()).toBe(false);

    // Filter by drift = moved
    await wrapper.get('[data-testid="markup-filter-drift"]').setValue('moved');
    expect(wrapper.find('[data-testid="markup-list-row-ann-moved"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="markup-list-row-ann-reshaped"]').exists()).toBe(false);

    // Grant annotation:manage -> sees "复核关闭", "清空", and single/batch reanchor!
    await wrapper.setProps({ canManageAnnotation: true });
    expect(wrapper.find('[data-testid="btn-status-closed-ann-moved"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="btn-markup-clear-all"]').exists()).toBe(true);
    await wrapper.get('[data-testid="btn-reanchor-ann-moved"]').trigger('click');
    expect(wrapper.emitted('reanchorSingle')?.[0]).toEqual(['ann-moved']);
    await wrapper.get('[data-testid="btn-batch-reanchor-moved"]').trigger('click');
    expect(wrapper.emitted('reanchorBatchMoved')).toHaveLength(1);

    cache.dispose();
    wrapper.unmount();
  });

  it('isolates per-annotation reply drafts, omits statusTransition on closed/resolved replies, and gates designer reanchor by authorSub', async () => {
    const stubClient = {
      isDisposed: () => false,
      fetchSnapshotBlob: vi.fn(async () => new Blob([new Uint8Array([0x89, 0x50])], { type: 'image/png' })),
    } as unknown as XCadClient;
    const cache = new SnapshotBlobLruCache(4);

    const openAnn = makeAnnotation({
      annotationId: 'ann-open',
      authorSub: 'reviewer-sub-1',
      status: 'open',
      drift: {
        state: 'moved',
        targetRevId: 'rev-2',
        driftPending: false,
        suggestedDeltaWcs: [10, 0],
        currentBboxWcs: [10, 0, 110, 100],
      },
    });
    const closedAnn = makeAnnotation({
      annotationId: 'ann-closed',
      authorSub: 'reviewer-sub-1',
      status: 'closed',
      drift: { state: 'intact', targetRevId: 'rev-2', driftPending: false },
    });

    const wrapper = mount(MarkupListPanel, {
      props: {
        open: true,
        items: [openAnn, closedAnn],
        selectedId: 'ann-open',
        canReplyAnnotation: true,
        canManageAnnotation: false,
        reviewerSub: 'designer-sub-other',
        client: stubClient,
        snapshotCache: cache,
        activeDocId: 'doc-1',
        activeRevNo: 2,
      },
    });
    await flushPromises();

    // Non-owner designer must NOT see single or batch reanchor buttons for reviewer's moved item
    expect(wrapper.find('[data-testid="btn-reanchor-ann-open"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="btn-batch-reanchor-moved"]').exists()).toBe(false);

    // Draft typed on ann-open is isolated when switching to ann-closed
    await wrapper.get('[data-testid="markup-reply-input-ann-open"]').setValue('草稿A');
    await wrapper.setProps({ selectedId: 'ann-closed' });
    expect((wrapper.get('[data-testid="markup-reply-input-ann-closed"]').element as HTMLInputElement).value).toBe('');

    // Submitting a comment on a closed annotation must NOT send statusTransition: 'replied'
    await wrapper.get('[data-testid="markup-reply-input-ann-closed"]').setValue('补充归档备注');
    await wrapper.get('[data-testid="btn-send-reply-ann-closed"]').trigger('click');
    const closedEmit = wrapper.emitted('addReply')?.[0]?.[0] as {
      annotationId: string;
      body: string;
      statusTransition?: string;
      onSuccess?: () => void;
    };
    expect(closedEmit.annotationId).toBe('ann-closed');
    expect(closedEmit.body).toBe('补充归档备注');
    expect(closedEmit.statusTransition).toBeUndefined();
    // Draft stays intact until onSuccess() runs!
    expect((wrapper.get('[data-testid="markup-reply-input-ann-closed"]').element as HTMLInputElement).value).toBe(
      '补充归档备注',
    );
    closedEmit.onSuccess?.();
    await flushPromises();
    expect((wrapper.get('[data-testid="markup-reply-input-ann-closed"]').element as HTMLInputElement).value).toBe('');

    // Switching back to ann-open preserves 草稿A and emits statusTransition: 'replied'
    await wrapper.setProps({ selectedId: 'ann-open' });
    expect((wrapper.get('[data-testid="markup-reply-input-ann-open"]').element as HTMLInputElement).value).toBe('草稿A');
    await wrapper.get('[data-testid="btn-send-reply-ann-open"]').trigger('click');
    const openEmit = wrapper.emitted('addReply')?.[1]?.[0] as {
      statusTransition?: string;
      onSuccess?: () => void;
      onSettled?: () => void;
    };
    expect(openEmit.statusTransition).toBe('replied');

    // Duplicate click while in-flight is blocked until onSettled() runs
    await wrapper.get('[data-testid="btn-send-reply-ann-open"]').trigger('click');
    expect(wrapper.emitted('addReply')?.length).toBe(2);

    // If draft text was edited before onSuccess fires, onSuccess must NOT clobber the newer draft
    openEmit.onSettled?.();
    await flushPromises();
    await wrapper.get('[data-testid="markup-reply-input-ann-open"]').setValue('草稿A-补充编辑');
    openEmit.onSuccess?.();
    await flushPromises();
    expect((wrapper.get('[data-testid="markup-reply-input-ann-open"]').element as HTMLInputElement).value).toBe(
      '草稿A-补充编辑',
    );

    // Optimistic unsaved local-ann-* items disable the reply composer until bound to a server UUID
    const localAnn = makeAnnotation({ annotationId: 'local-ann-99', status: 'open' });
    await wrapper.setProps({ items: [localAnn], selectedId: 'local-ann-99' });
    expect(
      (wrapper.get('[data-testid="markup-reply-input-local-ann-99"]').element as HTMLInputElement).disabled,
    ).toBe(true);

    // Parent-driven submittingReplyIds (e.g. during 409 overwrite retry) disables composer too
    await wrapper.setProps({
      items: [openAnn],
      selectedId: 'ann-open',
      submittingReplyIds: ['ann-open'],
    });
    expect(
      (wrapper.get('[data-testid="markup-reply-input-ann-open"]').element as HTMLInputElement).disabled,
    ).toBe(true);
    expect(
      (wrapper.get('[data-testid="btn-send-reply-ann-open"]').element as HTMLButtonElement).disabled,
    ).toBe(true);

    cache.dispose();
    wrapper.unmount();
  });
});

describe('RevisionHistoryPopover.vue', () => {
  it('lists revisions, switches revision, and triggers 1-click compare with previous version', async () => {
    const revs: RevisionSummaryDto[] = [
      {
        revId: 'rev-2',
        docId: 'doc-1',
        revNo: 2,
        sourceSha256: 's2',
        sourceFormat: 'dxf',
        status: 'ready',
        createdAtMs: 2000,
      },
      {
        revId: 'rev-1',
        docId: 'doc-1',
        revNo: 1,
        sourceSha256: 's1',
        sourceFormat: 'dxf',
        status: 'ready',
        createdAtMs: 1000,
      },
    ];
    const wrapper = mount(RevisionHistoryPopover, {
      props: {
        open: true,
        revisions: revs,
        activeRevId: 'rev-2',
        activeRevNo: 2,
        canWrite: true,
      },
    });

    await flushPromises();
    expect(wrapper.find('[data-testid="active-revision-badge"]').text()).toContain('V2');
    await wrapper.get('[data-testid="btn-compare-prev-revision"]').trigger('click');
    expect(wrapper.emitted('compareWithPrevious')?.[0]?.[0]).toMatchObject({ revId: 'rev-1', revNo: 1 });

    await wrapper.get('[data-testid="revision-item-v1"]').trigger('click');
    expect(wrapper.emitted('selectRevision')?.[0]?.[0]).toMatchObject({ revId: 'rev-1', revNo: 1 });
    wrapper.unmount();
  });
});

describe('App.vue M4c workbench integration (left rail count 7, 409 conflict recovery)', () => {
  it('preserves 7-entry left-tool-rail and resolves same-field 409 conflict via non-modal banner', async () => {
    const initialAnn = makeAnnotation({
      annotationId: 'ann-conflict',
      status: 'open',
      itemRev: 2,
    });
    const remoteLatest = makeAnnotation({
      annotationId: 'ann-conflict',
      status: 'replied',
      itemRev: 3,
    });
    const forcedResolved = makeAnnotation({
      annotationId: 'ann-conflict',
      status: 'resolved',
      itemRev: 4,
    });

    let patchCalls = 0;
    const docDetail: DrawingDetailDto = {
      docId: 'doc-1',
      title: 'plan.dxf',
      revId: 'rev-1',
      revNo: 1,
      sourceSha256: 'sha1',
      sourceFormat: 'dxf',
      status: 'ready',
      createdAtMs: 100,
      layouts: [
        {
          layoutId: 'lay-1',
          layoutIndex: 0,
          name: 'Model',
          isPaper: false,
          primCount: 10,
          xcfRawLen: 64,
          xcfStoredLen: 64,
          etag: 'etag-1',
          xcfUrl: '/api/v1/drawings/doc-1/layouts/lay-1/xcf',
        },
      ],
    };

    const stubClient = {
      isDisposed: () => false,
      dispose: vi.fn(),
      getBaseUrl: () => 'http://127.0.0.1:8090',
      getAuthToken: () => undefined,
      setUserIdentity: vi.fn(),
      getCoreHandshake: vi.fn(async () => 'xcad-core:0.1.0'),
      checkServerHealth: vi.fn(async () => ({ status: 'ok', engine: 'xcad', xcfVersion: 1 })),
      getSession: vi.fn(async () => ({
        authMode: 'open',
        userSub: 'u-1',
        userName: '王校审',
        roleLabel: null,
        capabilities: [
          'drawing:read',
          'drawing:upload',
          'drawing:delete',
          'drawing:export',
          'bookmark:manage',
          'annotation:create',
          'annotation:reply',
          'annotation:manage',
        ],
        watermarkEnforced: false,
      })),
      getDrawing: vi.fn(async () => docDetail),
      listRevisions: vi.fn(async () => [
        {
          revId: 'rev-1',
          docId: 'doc-1',
          revNo: 1,
          sourceSha256: 'sha1',
          sourceFormat: 'dxf',
          status: 'ready',
          createdAtMs: 100,
        },
      ]),
      fetchLayoutXcf: vi.fn(async () => new ArrayBuffer(32)),
      listAnnotations: vi.fn(async () => [initialAnn]),
      listBookmarks: vi.fn(async () => []),
      fetchSnapshotBlob: vi.fn(async () => new Blob([new Uint8Array([0x89, 0x50])], { type: 'image/png' })),
      patchAnnotation: vi.fn(async (_docId: string, _annId: string, payload: { baseRev: number }) => {
        patchCalls += 1;
        if (patchCalls === 1) {
          throw new AnnotationConflictError(
            'Concurrent edit conflict on status',
            remoteLatest,
            ['status'],
            false,
          );
        }
        expect(payload.baseRev).toBe(3);
        return forcedResolved;
      }),
    } as unknown as XCadClient;

    // Trigger ?docId=doc-1 auto-load
    window.history.replaceState({}, '', '/?docId=doc-1');
    const wrapper = mount(App, {
      props: { client: stubClient },
    });
    await flushPromises();

    // Left tool rail holds the complete 8 entries (OSnap lives exclusively in bottom capsule)
    expect(wrapper.findAll('[data-testid="left-tool-rail"] button').length).toBe(8);

    // Open MarkupToolSubPanel via left rail 批注 tool, open decoupled 批注台账 & select the annotation
    await wrapper.get('[data-testid="tool-markup"]').trigger('click');
    await flushPromises();
    await wrapper.get('[data-testid="toggle-markup-ledger"]').setValue(true);
    await flushPromises();
    await wrapper.get('[data-testid="markup-row-focus-ann-conflict"]').trigger('click');
    await flushPromises();

    // Trigger status transition -> first PATCH throws 409 Conflict -> non-modal banner appears!
    await wrapper.get('[data-testid="btn-status-resolved-ann-conflict"]').trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-testid="conflict-banner"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="conflict-banner"]').text()).toContain('replied');

    // Click "以我的修改覆盖重试" -> retries with baseRev=3 and closes banner
    await wrapper.get('[data-testid="btn-conflict-overwrite-local"]').trigger('click');
    await flushPromises();
    expect(patchCalls).toBe(2);
    expect(wrapper.find('[data-testid="conflict-banner"]').exists()).toBe(false);

    window.history.replaceState({}, '', '/');
    wrapper.unmount();
  });

  it('retries conflicted reply via addAnnotationReply preserving reply body and reconciles remote latest on banner dismiss', async () => {
    const initialAnn = makeAnnotation({
      annotationId: 'ann-reply-409',
      status: 'open',
      itemRev: 2,
    });
    const remoteLatest = makeAnnotation({
      annotationId: 'ann-reply-409',
      status: 'resolved',
      itemRev: 4,
    });
    const finalAnn = makeAnnotation({
      annotationId: 'ann-reply-409',
      status: 'replied',
      itemRev: 5,
      replies: [
        {
          replyId: 'r-1',
          annotationId: 'ann-reply-409',
          authorSub: 'u-1',
          authorName: '王校审',
          authorRole: 'reviewer',
          body: '并发冲突后必须保留的完整回复正文',
          statusTransition: 'replied',
          createdAtMs: 500,
        },
      ],
    });

    const docDetail: DrawingDetailDto = {
      docId: 'doc-r409',
      title: 'reply.dxf',
      revId: 'rev-1',
      revNo: 1,
      sourceSha256: 'sha1',
      sourceFormat: 'dxf',
      status: 'ready',
      createdAtMs: 100,
      layouts: [
        {
          layoutId: 'lay-1',
          layoutIndex: 0,
          name: 'Model',
          isPaper: false,
          primCount: 4,
          xcfRawLen: 64,
          xcfStoredLen: 64,
          etag: 'e1',
          xcfUrl: '/api/v1/drawings/doc-r409/layouts/lay-1/xcf',
        },
      ],
    };

    let replyCalls = 0;
    const addAnnotationReply = vi.fn(
      async (_docId: string, _annId: string, payload: { body: string; baseRev: number }) => {
        replyCalls += 1;
        if (replyCalls === 1) {
          throw new AnnotationConflictError('Conflict on status', remoteLatest, ['status'], false);
        }
        expect(payload.body).toBe('并发冲突后必须保留的完整回复正文');
        expect(payload.baseRev).toBe(4);
        return { annotation: finalAnn, reply: finalAnn.replies![0]! };
      },
    );
    const newerRemoteResolved = makeAnnotation({
      annotationId: 'ann-reply-409',
      status: 'resolved',
      itemRev: 6,
    });
    const patchAnnotation = vi.fn(async () => {
      throw new AnnotationConflictError('Conflict on status', newerRemoteResolved, ['status'], false);
    });

    const stubClient = {
      isDisposed: () => false,
      dispose: vi.fn(),
      getBaseUrl: () => 'http://127.0.0.1:8090',
      getAuthToken: () => undefined,
      setUserIdentity: vi.fn(),
      getCoreHandshake: vi.fn(async () => 'xcad-core:0.1.0'),
      checkServerHealth: vi.fn(async () => ({ status: 'ok', engine: 'xcad', xcfVersion: 1 })),
      getSession: vi.fn(async () => ({
        authMode: 'open',
        userSub: 'u-1',
        userName: '王校审',
        roleLabel: null,
        capabilities: [
          'drawing:read',
          'drawing:upload',
          'drawing:delete',
          'drawing:export',
          'bookmark:manage',
          'annotation:create',
          'annotation:reply',
          'annotation:manage',
        ],
        watermarkEnforced: false,
      })),
      getDrawing: vi.fn(async () => docDetail),
      listRevisions: vi.fn(async () => []),
      fetchLayoutXcf: vi.fn(async () => new ArrayBuffer(32)),
      listAnnotations: vi.fn(async () => [initialAnn]),
      listBookmarks: vi.fn(async () => []),
      fetchSnapshotBlob: vi.fn(async () => new Blob([new Uint8Array([0x89, 0x50])], { type: 'image/png' })),
      addAnnotationReply,
      patchAnnotation,
    } as unknown as XCadClient;

    window.history.replaceState({}, '', '/?docId=doc-r409');
    const wrapper = mount(App, { props: { client: stubClient } });
    await flushPromises();

    await wrapper.get('[data-testid="tool-markup"]').trigger('click');
    await flushPromises();
    await wrapper.get('[data-testid="toggle-markup-ledger"]').setValue(true);
    await flushPromises();
    await wrapper.get('[data-testid="markup-row-focus-ann-reply-409"]').trigger('click');
    await flushPromises();

    await wrapper
      .get('[data-testid="markup-reply-input-ann-reply-409"]')
      .setValue('并发冲突后必须保留的完整回复正文');
    await wrapper.get('[data-testid="btn-send-reply-ann-reply-409"]').trigger('click');
    await flushPromises();

    expect(wrapper.find('[data-testid="conflict-banner"]').exists()).toBe(true);
    await wrapper.get('[data-testid="btn-conflict-overwrite-local"]').trigger('click');
    await flushPromises();

    expect(addAnnotationReply).toHaveBeenCalledTimes(2);
    expect(patchAnnotation).not.toHaveBeenCalled();
    expect(wrapper.find('[data-testid="conflict-banner"]').exists()).toBe(false);
    expect(wrapper.get('[data-testid="markup-replies-ann-reply-409"]').text()).toContain(
      '并发冲突后必须保留的完整回复正文',
    );

    // Dismissing a 409 banner via [X] reconciles remoteLatest status into MarkupListPanel!
    await wrapper.get('[data-testid="btn-status-closed-ann-reply-409"]').trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-testid="conflict-banner"]').exists()).toBe(true);
    await wrapper.get('[data-testid="btn-conflict-dismiss"]').trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-testid="conflict-banner"]').exists()).toBe(false);
    expect(wrapper.get('[data-testid="markup-list-row-ann-reply-409"]').attributes('data-status')).toBe(
      'resolved',
    );

    window.history.replaceState({}, '', '/');
    wrapper.unmount();
  });

  it('gates remote grip ghosts by Hide All visibility and applies VPC0 viewport clip to drift & ghost overlays', async () => {
    const manager = new MarkupSessionManager();
    await manager.ensureReady();
    const clipCalls: number[] = [];
    const fillTextCalls: string[] = [];
    const ctx = {
      save: vi.fn(),
      restore: vi.fn(),
      setTransform: vi.fn(),
      clearRect: vi.fn(),
      scale: vi.fn(),
      beginPath: vi.fn(),
      moveTo: vi.fn(),
      lineTo: vi.fn(),
      closePath: vi.fn(),
      clip: vi.fn(() => clipCalls.push(1)),
      stroke: vi.fn(),
      fill: vi.fn(),
      fillRect: vi.fn(),
      strokeRect: vi.fn(),
      setLineDash: vi.fn(),
      measureText: vi.fn(() => ({ width: 48 })),
      fillText: vi.fn((text: string) => fillTextCalls.push(text)),
      arc: vi.fn(),
    } as unknown as CanvasRenderingContext2D;
    const canvas = {
      width: 400,
      height: 300,
      getContext: () => ctx,
    } as unknown as HTMLCanvasElement;
    const camera = {
      viewportWidth: 400,
      viewportHeight: 300,
      worldToScreen: (x: number, y: number): [number, number] => [x, 300 - y],
    } as unknown as CadCamera;

    const movedPaperItem = makeAnnotation({
      annotationId: 'ann-vp',
      anchor: {
        mode: 'entity',
        entityHandleHex: '0000000000001001',
        viewportId: 2,
        entityGeomHash32: 1,
        entityBboxWcs: [10, 10, 50, 50],
        anchorWcs: [30, 30],
      },
      drift: {
        state: 'moved',
        targetRevId: 'rev-2',
        driftPending: false,
        suggestedDeltaWcs: [20, 0],
        currentBboxWcs: [30, 10, 70, 50],
      },
    });
    const ghost = {
      clientId: 'peer-1',
      displayName: '李设计',
      annotationId: 'ann-vp',
      viewportId: 2,
      kind: 'rect' as const,
      params: [10, 10, 50, 50],
      style: { ...DEFAULT_MARKUP_STYLE },
      colorKey: 'cyan' as const,
    };
    const cursor = {
      clientId: 'peer-1',
      displayName: '李设计',
      role: 'designer' as const,
      targetX: 100,
      targetY: 100,
      renderX: 100,
      renderY: 100,
      colorKey: 'cyan' as const,
      updatedAtMs: Date.now(),
    };
    const getClip = vi.fn(() => [
      [0, 0],
      [200, 0],
      [200, 200],
      [0, 200],
    ] as [number, number][]);

    // Visible=false (Hide All): hides remote grip ghosts while keeping remote cursors visible
    drawMarkupOverlay(canvas, camera, manager, [movedPaperItem], null, false, null, getClip, {
      remoteCursors: [cursor],
      remoteGripGhosts: [ghost],
    });
    expect(fillTextCalls.some((t) => t.includes('正在拖拽'))).toBe(false);
    expect(fillTextCalls.some((t) => t.includes('李设计'))).toBe(true);
    expect(clipCalls.length).toBe(0);

    // Visible=true: draws markup + drift guide + remote grip ghost, all clipped via VPC0 polygon (3 clip calls)
    // and per-frame clipCache resolves viewportId=2 only once!
    fillTextCalls.length = 0;
    getClip.mockClear();
    drawMarkupOverlay(canvas, camera, manager, [movedPaperItem], null, true, null, getClip, {
      remoteCursors: [cursor],
      remoteGripGhosts: [ghost],
    });
    expect(fillTextCalls.some((t) => t.includes('正在拖拽'))).toBe(true);
    expect(clipCalls.length).toBe(3);
    expect(getClip).toHaveBeenCalledTimes(1);
    manager.dispose();
  });

  it('does not wipe active markups or re-trigger scene reset when same-revId activeDrawing metadata refreshes', async () => {
    const initialAnn = makeAnnotation({
      annotationId: 'ann-keep-on-refresh',
      contentText: '元数据刷新时不可清空',
      status: 'open',
      itemRev: 1,
    });
    const docDetail: DrawingDetailDto = {
      docId: 'doc-same-rev',
      title: 'same.dxf',
      revId: 'rev-1',
      revNo: 1,
      sourceSha256: 'sha1',
      sourceFormat: 'dxf',
      status: 'ready',
      createdAtMs: 100,
      missingImages: ['missing.png'],
      layouts: [
        {
          layoutId: 'lay-1',
          layoutIndex: 0,
          name: 'Model',
          isPaper: false,
          primCount: 4,
          xcfRawLen: 64,
          xcfStoredLen: 64,
          etag: 'e1',
          xcfUrl: '/api/v1/drawings/doc-same-rev/layouts/lay-1/xcf',
        },
      ],
    };
    const updatedDetail: DrawingDetailDto = {
      ...docDetail,
      missingImages: [],
      rasterBindings: { 'missing.png': '/api/v1/drawings/doc-same-rev/images/img-1' },
    };

    const listAnnotations = vi.fn(async () => [initialAnn]);
    const uploadCompanionImages = vi.fn(async () => updatedDetail);
    const stubClient = {
      isDisposed: () => false,
      dispose: vi.fn(),
      getBaseUrl: () => 'http://127.0.0.1:8090',
      getAuthToken: () => undefined,
      setUserIdentity: vi.fn(),
      getCoreHandshake: vi.fn(async () => 'xcad-core:0.1.0'),
      checkServerHealth: vi.fn(async () => ({ status: 'ok', engine: 'xcad', xcfVersion: 1 })),
      getSession: vi.fn(async () => ({
        authMode: 'open',
        userSub: 'u-1',
        userName: '王校审',
        roleLabel: null,
        capabilities: [
          'drawing:read',
          'drawing:upload',
          'drawing:delete',
          'drawing:export',
          'bookmark:manage',
          'annotation:create',
          'annotation:reply',
          'annotation:manage',
        ],
        watermarkEnforced: false,
      })),
      getDrawing: vi.fn(async () => docDetail),
      listRevisions: vi.fn(async () => []),
      fetchLayoutXcf: vi.fn(async () => new ArrayBuffer(32)),
      listAnnotations,
      listBookmarks: vi.fn(async () => []),
      uploadCompanionImages,
      fetchSnapshotBlob: vi.fn(async () => new Blob([new Uint8Array([0x89, 0x50])], { type: 'image/png' })),
    } as unknown as XCadClient;

    window.history.replaceState({}, '', '/?docId=doc-same-rev');
    const wrapper = mount(App, { props: { client: stubClient } });
    await flushPromises();
    const initialListCalls = listAnnotations.mock.calls.length;
    expect(initialListCalls).toBeGreaterThanOrEqual(1);

    // Open MarkupToolSubPanel via left rail 批注 tool & toggle decoupled 批注台账 -> confirm annotation is loaded
    await wrapper.get('[data-testid="tool-markup"]').trigger('click');
    await flushPromises();
    await wrapper.get('[data-testid="toggle-markup-ledger"]').setValue(true);
    await flushPromises();
    expect(wrapper.find('[data-testid="markup-list-row-ann-keep-on-refresh"]').exists()).toBe(true);

    // Trigger companion image upload (replaces activeDrawing object with identical docId/layoutName/revId)
    const compInput = wrapper.get('[data-testid="companion-file-input"]');
    const pngFile = new File([new Uint8Array([0x89, 0x50, 0x4e, 0x47])], 'missing.png', {
      type: 'image/png',
    });
    Object.defineProperty(compInput.element, 'files', { value: [pngFile], configurable: true });
    await compInput.trigger('change');
    await flushPromises();

    expect(uploadCompanionImages).toHaveBeenCalledWith(
      'doc-same-rev',
      [{ file: pngFile, filename: 'missing.png' }],
      'rev-1',
    );
    // Watcher must NOT re-fire or clear markups on same (docId, layoutName, revId)!
    expect(listAnnotations.mock.calls.length).toBe(initialListCalls);
    expect(wrapper.find('[data-testid="markup-list-row-ann-keep-on-refresh"]').exists()).toBe(true);

    window.history.replaceState({}, '', '/');
    wrapper.unmount();
  });

  it('ignores echoed annotation.cleared after local Clear All HTTP resolves so post-clear annotations survive', async () => {
    const sockets: Array<{
      onopen: ((ev: unknown) => void) | null;
      onmessage: ((ev: { data: unknown }) => void) | null;
      onclose: ((ev: unknown) => void) | null;
      onerror: ((ev: unknown) => void) | null;
      readyState: number;
      send: (d: string) => void;
      close: () => void;
    }> = [];
    const origWs = globalThis.WebSocket;
    (globalThis as unknown as Record<string, unknown>)['WebSocket'] = class MockRoomWs {
      readyState = 1;
      onopen: ((ev: unknown) => void) | null = null;
      onmessage: ((ev: { data: unknown }) => void) | null = null;
      onclose: ((ev: unknown) => void) | null = null;
      onerror: ((ev: unknown) => void) | null = null;
      constructor() {
        sockets.push(this);
        queueMicrotask(() => this.onopen?.({}));
      }
      send(): void {}
      close(): void {
        this.readyState = 3;
      }
    };

    try {
      const initialAnn = makeAnnotation({
        annotationId: 'ann-pre-clear',
        docId: 'doc-clear-echo',
        contentText: '清屏前批注',
      });
      const postClearAnn = makeAnnotation({
        annotationId: 'ann-post-clear',
        docId: 'doc-clear-echo',
        contentText: '清屏后新建批注',
        itemRev: 1,
      });
      const docDetail: DrawingDetailDto = {
        docId: 'doc-clear-echo',
        title: 'clear.dxf',
        revId: 'rev-1',
        revNo: 1,
        sourceSha256: 'sha1',
        sourceFormat: 'dxf',
        status: 'ready',
        createdAtMs: 100,
        layouts: [
          {
            layoutId: 'lay-1',
            layoutIndex: 0,
            name: 'Model',
            isPaper: false,
            primCount: 4,
            xcfRawLen: 64,
            xcfStoredLen: 64,
            etag: 'e1',
            xcfUrl: '/api/v1/drawings/doc-clear-echo/layouts/lay-1/xcf',
          },
        ],
      };

      const clearAnnotations = vi.fn(async () => ({ deletedCount: 1 }));
      const stubClient = {
        isDisposed: () => false,
        dispose: vi.fn(),
        getBaseUrl: () => 'http://127.0.0.1:8090',
        getAuthToken: () => undefined,
        setUserIdentity: vi.fn(),
        getCoreHandshake: vi.fn(async () => 'xcad-core:0.1.0'),
        checkServerHealth: vi.fn(async () => ({ status: 'ok', engine: 'xcad', xcfVersion: 1 })),
        getSession: vi.fn(async () => ({
          authMode: 'open',
          userSub: 'u-1',
          userName: '王校审',
          roleLabel: null,
        capabilities: [
          'drawing:read',
          'drawing:upload',
          'drawing:delete',
          'drawing:export',
          'bookmark:manage',
          'annotation:create',
          'annotation:reply',
          'annotation:manage',
        ],
          watermarkEnforced: false,
        })),
        getDrawing: vi.fn(async () => docDetail),
        listRevisions: vi.fn(async () => []),
        fetchLayoutXcf: vi.fn(async () => new ArrayBuffer(32)),
        listAnnotations: vi.fn(async () => [initialAnn]),
        listBookmarks: vi.fn(async () => []),
        clearAnnotations,
        fetchSnapshotBlob: vi.fn(async () => new Blob([new Uint8Array([0x89, 0x50])], { type: 'image/png' })),
      } as unknown as XCadClient;

      window.history.replaceState({}, '', '/?docId=doc-clear-echo');
      const wrapper = mount(App, { props: { client: stubClient } });
      await flushPromises();
      await wrapper.get('[data-testid="tool-markup"]').trigger('click');
      await flushPromises();
      await wrapper.get('[data-testid="toggle-markup-ledger"]').setValue(true);
      await flushPromises();
      expect(wrapper.find('[data-testid="markup-list-row-ann-pre-clear"]').exists()).toBe(true);

      // Confirm Clear All inside markup mode -> HTTP DELETE resolves BEFORE WS echo arrives
      await wrapper.get('[data-testid="btn-markup-clear-all"]').trigger('click');
      await flushPromises();
      const clearDialogEl = wrapper.get('[data-testid="clear-markups-dialog"]').element as HTMLDialogElement;
      clearDialogEl.returnValue = 'confirm';
      clearDialogEl.dispatchEvent(new Event('close'));
      await flushPromises();
      expect(clearAnnotations).toHaveBeenCalledTimes(1);

      // Deliver a post-clear annotation.created followed by the delayed local annotation.cleared echo
      const ws = sockets[sockets.length - 1]!;
      expect(ws).toBeDefined();
      ws.onmessage?.({
        data: JSON.stringify({
          type: 'annotation.created',
          annotation: {
            annotationId: postClearAnn.annotationId,
            docId: postClearAnn.docId,
            createdRevId: postClearAnn.createdRevId,
            anchoredRevId: postClearAnn.anchoredRevId,
            layoutName: postClearAnn.layoutName,
            kind: postClearAnn.kind,
            anchorMode: postClearAnn.anchor.mode,
            entityHandleHex: postClearAnn.anchor.entityHandleHex,
            viewportId: postClearAnn.anchor.viewportId,
            entityGeomHash32: postClearAnn.anchor.entityGeomHash32,
            entityBboxWcs: postClearAnn.anchor.entityBboxWcs,
            anchorWcs: postClearAnn.anchor.anchorWcs,
            geometry: postClearAnn.geometry,
            style: postClearAnn.style,
            contentText: postClearAnn.contentText,
            status: postClearAnn.status,
            severity: postClearAnn.severity,
            assignee: postClearAnn.assignee,
            authorSub: postClearAnn.authorSub,
            authorName: postClearAnn.authorName,
            authorRole: postClearAnn.authorRole,
            snapshotHashHex: null,
            itemRev: 1,
            createdAtMs: 200,
            updatedAtMs: 200,
            replies: [],
          },
        }),
      });
      await flushPromises();
      expect(wrapper.find('[data-testid="markup-list-row-ann-post-clear"]').exists()).toBe(true);

      // Delayed WS echo of our own Clear All must be ignored as a no-op -> post-clear annotation survives!
      ws.onmessage?.({
        data: JSON.stringify({
          type: 'annotation.cleared',
          docId: 'doc-clear-echo',
          layoutName: 'Model',
        }),
      });
      await flushPromises();
      expect(wrapper.find('[data-testid="markup-list-row-ann-post-clear"]').exists()).toBe(true);

      window.history.replaceState({}, '', '/');
      wrapper.unmount();
    } finally {
      (globalThis as unknown as Record<string, unknown>)['WebSocket'] = origWs;
    }
  });
});
