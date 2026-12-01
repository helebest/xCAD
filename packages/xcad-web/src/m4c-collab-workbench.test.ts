import {
  AnnotationConflictError,
  DEFAULT_MARKUP_STYLE,
  type AnnotationItem,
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
});

describe('ReviewerIdentityCapsule.vue (Open vs Bearer dual-mode)', () => {
  it('allows editing name and switching roles in Open mode and emits updateIdentity', async () => {
    const wrapper = mount(ReviewerIdentityCapsule, {
      props: {
        authMode: 'open',
        userName: '王校审',
        userRole: 'reviewer',
        userSub: 'local-reviewer',
        peerCount: 1,
        connectionState: 'connected',
      },
    });

    expect(wrapper.find('[data-testid="reviewer-identity-name"]').text()).toContain('王校审');
    expect(wrapper.find('[data-testid="collab-peer-count"]').text()).toContain('2');

    await wrapper.get('[data-testid="btn-reviewer-identity"]').trigger('click');
    await flushPromises();
    await wrapper.get('[data-testid="identity-name-input"]').setValue('李设计');
    await wrapper.get('[data-testid="identity-role-designer"]').trigger('click');
    await wrapper.get('[data-testid="btn-apply-identity"]').trigger('click');

    expect(wrapper.emitted('updateIdentity')?.[0]).toEqual([
      { userName: '李设计', userRole: 'designer' },
    ]);
    wrapper.unmount();
  });

  it('displays locked read-only identity badge in Bearer mode with no editable controls', () => {
    const wrapper = mount(ReviewerIdentityCapsule, {
      props: {
        authMode: 'bearer',
        userName: '张总工',
        userRole: 'admin',
        userSub: 'sso-user-99',
        peerCount: 0,
        connectionState: 'connected',
      },
    });

    expect(wrapper.find('[data-testid="reviewer-identity-locked"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="btn-reviewer-identity"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="reviewer-identity-name"]').text()).toContain('张总工');
    expect(wrapper.find('[data-testid="reviewer-identity-role"]').text()).toContain('管理员');
    wrapper.unmount();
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
        reviewerRole: 'designer',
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

    // Designer sees "标记已改", does NOT see reviewer-only "复核关闭" / "驳回重开"
    expect(wrapper.find('[data-testid="btn-status-resolved-ann-moved"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="btn-status-closed-ann-moved"]').exists()).toBe(false);

    // Filter by drift = moved
    await wrapper.get('[data-testid="markup-filter-drift"]').setValue('moved');
    expect(wrapper.find('[data-testid="markup-list-row-ann-moved"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="markup-list-row-ann-reshaped"]').exists()).toBe(false);

    // Trigger single & batch reanchor
    await wrapper.get('[data-testid="btn-reanchor-ann-moved"]').trigger('click');
    expect(wrapper.emitted('reanchorSingle')?.[0]).toEqual(['ann-moved']);
    await wrapper.get('[data-testid="btn-batch-reanchor-moved"]').trigger('click');
    expect(wrapper.emitted('reanchorBatchMoved')).toHaveLength(1);

    // Switch role to reviewer -> sees "复核关闭"
    await wrapper.setProps({ reviewerRole: 'reviewer' });
    expect(wrapper.find('[data-testid="btn-status-closed-ann-moved"]').exists()).toBe(true);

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
        userRole: 'reviewer',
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

    // Left tool rail MUST stay strictly 7 entries in M4c
    expect(wrapper.findAll('[data-testid="left-tool-rail"] button').length).toBe(7);

    // Open MarkupListPanel & select the annotation
    await wrapper.get('[data-testid="btn-markup-list"]').trigger('click');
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
});
