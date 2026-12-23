import { describe, expect, it, vi } from 'vitest';
import { DEFAULT_MARKUP_STYLE, XCadClient } from '../index.js';

describe('XCadClient markup & bookmark persistence API contract (M4a wire alignment)', () => {
  it('encodes X-XCad-User-Name with RFC 3986 percent-encoding and sends X-XCad-Confirm-Clear on clearAnnotations', async () => {
    const calls: Array<{ url: string; init: RequestInit }> = [];
    const mockFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      calls.push({ url: String(input), init: init ?? {} });
      return new Response(JSON.stringify({ docId: 'doc-42', layoutName: 'Model', deletedCount: 3 }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      });
    }) as unknown as typeof fetch;

    const client = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      fetchImpl: mockFetch,
      userSub: 'u-01',
      userName: '张工（结构）',
    });

    const res = await client.clearAnnotations('doc-42', 'Model');
    expect(res.deletedCount).toBe(3);
    expect(res.clearedCount).toBe(3);
    expect(calls.length).toBe(1);
    const headers = calls[0]!.init.headers as Record<string, string>;
    expect(headers['X-XCad-User-Sub']).toBe('u-01');
    expect(headers['X-XCad-User-Name']).toBe(encodeURIComponent('张工（结构）'));
    expect(headers['X-XCad-User-Role']).toBeUndefined();
    expect(headers['X-XCad-Confirm-Clear']).toBe('true');
    expect(calls[0]!.url).toContain('/api/v1/drawings/doc-42/annotations?layoutName=Model');
  });

  it('serializes flat M4a CreateAnnotationRequest and deserializes flat AnnotationDto + nested SessionResponseDto', async () => {
    let postedBody: Record<string, unknown> | null = null;
    const mockFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.endsWith('/api/v1/session')) {
        return new Response(
          JSON.stringify({
            authMode: 'open',
            user: {
              sub: 'rev-1',
              displayName: '王审图',
              roleLabel: '结构校审',
              capabilities: ['drawing:read', 'annotation:create', 'annotation:reply', 'annotation:manage'],
            },
            watermarkEnforced: false,
            embedAllowedOrigins: [],
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
      postedBody = JSON.parse(String(init?.body ?? '{}')) as Record<string, unknown>;
      return new Response(
        JSON.stringify({
          annotationId: 'ann-uuid-1',
          docId: 'doc-9',
          createdRevId: 'rev-1',
          anchoredRevId: 'rev-1',
          layoutName: 'Model',
          kind: 'rev-cloud-rect',
          anchorMode: 'entity',
          entityHandleHex: '0000000000001a2b',
          viewportId: 0,
          entityGeomHash32: 12345,
          entityBboxWcs: [0, 0, 200, 120],
          anchorWcs: [10, 20],
          geometry: { params: [4, 10, 20, 50, 60] },
          style: { color: 'red', lineWidthPx: 2, opacity: 1, fontSizePx: 14, bordered: false },
          contentText: '',
          status: 'open',
          severity: 'minor',
          assignee: '',
          authorSub: 'rev-1',
          authorName: '王审图',
          authorRole: 'reviewer',
          snapshotHashHex: null,
          itemRev: 1,
          createdAtMs: 100,
          updatedAtMs: 100,
          replies: [],
        }),
        { status: 201, headers: { 'Content-Type': 'application/json' } },
      );
    }) as unknown as typeof fetch;

    const client = new XCadClient({ baseUrl: 'http://127.0.0.1:8090', fetchImpl: mockFetch });
    const session = await client.getSession();
    expect(session.userSub).toBe('rev-1');
    expect(session.userName).toBe('王审图');
    expect(session.roleLabel).toBe('结构校审');
    expect(session.capabilities).toEqual([
      'drawing:read',
      'annotation:create',
      'annotation:reply',
      'annotation:manage',
    ]);

    const created = await client.createAnnotation('doc-9', {
      revId: 'rev-1',
      layoutId: 'lay-1',
      layoutName: 'Model',
      kind: 'rev-cloud-rect',
      anchor: {
        mode: 'entity',
        entityHandleHex: '0000000000001a2b',
        viewportId: 0,
        entityGeomHash32: 12345,
        entityBboxWcs: [0, 0, 200, 120],
        anchorWcs: [10, 20],
      },
      geometry: { params: [4, 10, 20, 50, 60] },
      style: { ...DEFAULT_MARKUP_STYLE },
    });

    expect(postedBody).toMatchObject({
      revId: 'rev-1',
      layoutId: 'lay-1',
      layoutName: 'Model',
      kind: 'rev-cloud-rect',
      anchorMode: 'entity',
      entityHandleHex: '0000000000001a2b',
      anchorWcs: [10, 20],
      geometry: { params: [4, 10, 20, 50, 60] },
    });
    expect(created.annotationId).toBe('ann-uuid-1');
    expect(created.anchor.mode).toBe('entity');
    expect(created.anchor.entityHandleHex).toBe('0000000000001a2b');
    expect(created.geometry.params).toEqual([4, 10, 20, 50, 60]);
  });

  it('preserves drift diagnostics and replies on listAnnotations and sends narrowed patch.anchor', async () => {
    let patchedBody: Record<string, unknown> | null = null;
    const mockFetch = vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => {
      if (init?.method === 'PATCH') {
        patchedBody = JSON.parse(String(init.body ?? '{}')) as Record<string, unknown>;
      }
      const dto = {
        annotationId: 'ann-d1',
        docId: 'doc-9',
        createdRevId: 'rev-1',
        anchoredRevId: 'rev-1',
        layoutName: 'Model',
        kind: 'line',
        anchorMode: 'entity',
        entityHandleHex: '0000000000001a2b',
        viewportId: 0,
        entityGeomHash32: 99,
        entityBboxWcs: [0, 0, 10, 10],
        anchorWcs: [5, 5],
        geometry: { params: [0, 0, 10, 10] },
        style: { ...DEFAULT_MARKUP_STYLE },
        contentText: '',
        status: 'open',
        severity: 'minor',
        assignee: '',
        authorSub: 'rev-1',
        authorName: '审图员',
        authorRole: 'reviewer',
        snapshotHashHex: null,
        itemRev: 2,
        createdAtMs: 100,
        updatedAtMs: 200,
        replies: [
          {
            replyId: 'rep-1',
            annotationId: 'ann-d1',
            authorSub: 'des-1',
            authorName: '设计师',
            authorRole: 'designer',
            body: '已调整',
            statusTransition: 'replied',
            createdAtMs: 150,
          },
        ],
        drift: {
          state: 'moved',
          targetRevId: 'rev-2',
          driftPending: false,
          suggestedDeltaWcs: [12.5, -3.5],
          currentBboxWcs: [12.5, -3.5, 22.5, 6.5],
          currentGeomHash32: 99,
        },
      };
      return new Response(JSON.stringify(init?.method === 'PATCH' ? dto : [dto]), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      });
    }) as unknown as typeof fetch;

    const client = new XCadClient({ baseUrl: 'http://127.0.0.1:8090', fetchImpl: mockFetch });
    const list = await client.listAnnotations('doc-9', { layoutName: 'Model', targetRevId: 'rev-2' });
    expect(list[0]?.drift).toEqual({
      state: 'moved',
      targetRevId: 'rev-2',
      driftPending: false,
      suggestedDeltaWcs: [12.5, -3.5],
      currentBboxWcs: [12.5, -3.5, 22.5, 6.5],
      currentGeomHash32: 99,
    });
    expect(list[0]?.replies?.[0]?.body).toBe('已调整');

    await client.patchAnnotation('doc-9', 'ann-d1', {
      baseRev: 2,
      patch: { anchor: { anchorWcs: [17.5, 1.5], entityBboxWcs: [12.5, -3.5, 22.5, 6.5] } },
    });
    expect(patchedBody).toEqual({
      baseRev: 2,
      patch: { anchor: [17.5, 1.5], entityBboxWcs: [12.5, -3.5, 22.5, 6.5] },
    });
  });

  it('serializes and deserializes photo-pin attachments on createAnnotation and patchAnnotation', async () => {
    const bodies: Array<{ method: string; body: Record<string, unknown> }> = [];
    const mockFetch = vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => {
      const method = init?.method ?? 'GET';
      const parsed = init?.body ? (JSON.parse(String(init.body)) as Record<string, unknown>) : {};
      bodies.push({ method, body: parsed });
      return new Response(
        JSON.stringify({
          annotationId: 'ann-photo-1',
          docId: 'doc-9',
          createdRevId: 'rev-1',
          anchoredRevId: 'rev-1',
          layoutName: 'Model',
          kind: 'photo-pin',
          anchorMode: 'manual_wcs',
          entityHandleHex: '0000000000000000',
          viewportId: 0,
          entityGeomHash32: 0,
          entityBboxWcs: null,
          anchorWcs: [120, 240],
          geometry: { params: [120, 240, 12] },
          style: { ...DEFAULT_MARKUP_STYLE },
          contentText: '现场梁底裂缝',
          status: 'open',
          severity: 'major',
          assignee: '',
          authorSub: 'rev-1',
          authorName: '审图员',
          authorRole: 'reviewer',
          snapshotHashHex: null,
          attachments: [
            { snapshotHashHex: '0123456789abcdef', caption: '正面' },
            { imageUrl: 'https://example.invalid/site-2.png', caption: '侧面' },
          ],
          itemRev: 1,
          createdAtMs: 100,
          updatedAtMs: 100,
        }),
        { status: method === 'POST' ? 201 : 200, headers: { 'Content-Type': 'application/json' } },
      );
    }) as unknown as typeof fetch;

    const client = new XCadClient({ baseUrl: 'http://127.0.0.1:8090', fetchImpl: mockFetch });
    const created = await client.createAnnotation('doc-9', {
      layoutName: 'Model',
      kind: 'photo-pin',
      anchor: {
        mode: 'manual_wcs',
        entityHandleHex: '0000000000000000',
        viewportId: 0,
        entityGeomHash32: 0,
        entityBboxWcs: null,
        anchorWcs: [120, 240],
      },
      geometry: { params: [120, 240, 12] },
      style: { ...DEFAULT_MARKUP_STYLE },
      contentText: '现场梁底裂缝',
      attachments: [
        { snapshotHashHex: '0123456789abcdef', caption: '正面' },
        { imageUrl: 'https://example.invalid/site-2.png', caption: '侧面' },
      ],
    });
    expect(created.kind).toBe('photo-pin');
    expect(created.attachments).toEqual([
      { snapshotHashHex: '0123456789abcdef', caption: '正面' },
      { imageUrl: 'https://example.invalid/site-2.png', caption: '侧面' },
    ]);
    expect(bodies[0]?.body['attachments']).toEqual(created.attachments);

    await client.patchAnnotation('doc-9', 'ann-photo-1', {
      baseRev: 1,
      patch: { attachments: [{ snapshotHashHex: '0123456789abcdef', caption: '更新说明' }] },
    });
    expect((bodies[1]?.body['patch'] as Record<string, unknown>)['attachments']).toEqual([
      { snapshotHashHex: '0123456789abcdef', caption: '更新说明' },
    ]);
  });
});
