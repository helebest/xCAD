import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  XCadClient,
  type DrawingDetailDto,
  type DrawingSummaryDto,
  type DrawingThumbnailUploadDto,
  type UploadDrawingOptions,
} from './index.js';

function makeDetail(docId = 'doc-1'): DrawingDetailDto {
  return {
    docId,
    title: 'plan.dxf',
    revId: 'rev-1',
    revNo: 1,
    sourceSha256: 'abc',
    sourceFormat: 'dxf',
    status: 'ready',
    createdAtMs: 1_700_000_000_000,
    layouts: [],
    thumbnailUrl: `/api/v1/drawings/${docId}/thumbnail?v=0123456789abcdef`,
  };
}

describe('XCadClient add-drawing progress, delete, and thumbnail APIs', () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it('uploadDrawingWithAssets preserves 1..3-arg calls, supports fetchImpl progress & AbortSignal', async () => {
    const calls: Array<{ url: string; init?: RequestInit }> = [];
    const fetchImpl: typeof fetch = async (input, init) => {
      calls.push({ url: String(input), ...(init ? { init } : {}) });
      if (init?.signal?.aborted) {
        const err = new Error('aborted');
        err.name = 'AbortError';
        throw err;
      }
      return new Response(JSON.stringify(makeDetail('doc-fetch')), {
        status: 201,
        headers: { 'Content-Type': 'application/json' },
      });
    };

    const client = new XCadClient({
      baseUrl: 'https://cad.example.com',
      authToken: 'tok-123',
      fetchImpl,
    });

    const cadBlob = new Blob(['0\nEOF\n'], { type: 'application/octet-stream' });
    const progressEvents: Array<[number, number]> = [];
    const opts: UploadDrawingOptions = {
      onUploadProgress: (loaded, total) => progressEvents.push([loaded, total]),
    };

    // Legacy 2-arg call works
    const legacyDetail = await client.uploadDrawingWithAssets(cadBlob, 'legacy.dxf');
    expect(legacyDetail.docId).toBe('doc-fetch');
    expect(legacyDetail.thumbnailUrl).toBe('/api/v1/drawings/doc-fetch/thumbnail?v=0123456789abcdef');

    // 4-arg call invokes onUploadProgress on response
    const withProgress = await client.uploadDrawingWithAssets(cadBlob, 'plan.dxf', [], opts);
    expect(withProgress.docId).toBe('doc-fetch');
    expect(progressEvents).toEqual([[cadBlob.size, cadBlob.size]]);

    // Pre-aborted signal rejects with AbortError without invoking fetch
    const preAbort = new AbortController();
    preAbort.abort();
    const prevCount = calls.length;
    await expect(
      client.uploadDrawingWithAssets(cadBlob, 'aborted.dxf', [], { signal: preAbort.signal }),
    ).rejects.toMatchObject({ name: 'AbortError' });
    expect(calls.length).toBe(prevCount);

    client.dispose();
  });

  it('uploadDrawingWithAssets uses XMLHttpRequest when no custom fetchImpl and onUploadProgress is set', async () => {
    const sentHeaders: Record<string, string> = {};
    let capturedMethod = '';
    let capturedUrl = '';
    let activeXhr: FakeXhr | null = null;

    class FakeXhr {
      status = 0;
      responseText = '';
      aborted = false;
      upload: { onprogress: ((ev: ProgressEvent) => void) | null } = { onprogress: null };
      onload: (() => void) | null = null;
      onerror: (() => void) | null = null;
      onabort: (() => void) | null = null;

      open(method: string, url: string) {
        capturedMethod = method;
        capturedUrl = url;
        activeXhr = this;
      }
      setRequestHeader(k: string, v: string) {
        sentHeaders[k] = v;
      }
      send() {
        queueMicrotask(() => {
          if (this.aborted) return;
          this.upload.onprogress?.({
            lengthComputable: true,
            loaded: 50,
            total: 100,
          } as ProgressEvent);
          this.upload.onprogress?.({
            lengthComputable: true,
            loaded: 100,
            total: 100,
          } as ProgressEvent);
          this.status = 201;
          this.responseText = JSON.stringify(makeDetail('doc-xhr'));
          this.onload?.();
        });
      }
      abort() {
        this.aborted = true;
        this.onabort?.();
      }
    }

    vi.stubGlobal('XMLHttpRequest', FakeXhr);
    const client = new XCadClient({
      baseUrl: 'https://cad.example.com',
      authToken: 'tok-xhr',
    });

    const events: Array<[number, number]> = [];
    const detail = await client.uploadDrawingWithAssets(
      new Blob(['hello']),
      'xhr.dxf',
      undefined,
      {
        onUploadProgress: (loaded, total) => events.push([loaded, total]),
      },
    );
    expect(capturedMethod).toBe('POST');
    expect(capturedUrl).toBe('https://cad.example.com/api/v1/drawings');
    expect(sentHeaders['Authorization']).toBe('Bearer tok-xhr');
    expect(sentHeaders['Accept']).toBe('application/json');
    expect(events).toEqual([
      [50, 100],
      [100, 100],
    ]);
    expect(detail.docId).toBe('doc-xhr');

    // In-flight abort BEFORE upload finishes cancels XHR and rejects with AbortError
    class HangingXhr extends FakeXhr {
      override send() {
        // Stay pending until aborted
      }
    }
    vi.stubGlobal('XMLHttpRequest', HangingXhr);
    const ac = new AbortController();
    const pending = client.uploadDrawingWithAssets(new Blob(['hello']), 'cancel.dxf', [], {
      signal: ac.signal,
      onUploadProgress: () => {},
    });
    expect(activeXhr).not.toBeNull();
    ac.abort();
    await expect(pending).rejects.toMatchObject({ name: 'AbortError' });
    expect((activeXhr as FakeXhr | null)?.aborted).toBe(true);

    // Abort AFTER upload body has been sent (Stage B server conversion) MUST NOT abort XHR,
    // allowing 201 Created DrawingDetailDto to resolve so callers can DELETE the staged docId.
    class ServerConvertingXhr {
      status = 0;
      responseText = '';
      aborted = false;
      upload: {
        onprogress: ((ev: ProgressEvent) => void) | null;
        onload: (() => void) | null;
      } = { onprogress: null, onload: null };
      onload: (() => void) | null = null;
      onerror: (() => void) | null = null;
      onabort: (() => void) | null = null;

      open() {
        activeStageBXhr = this;
      }
      setRequestHeader() {}
      send() {
        this.upload.onprogress?.({
          lengthComputable: true,
          loaded: 100,
          total: 100,
        } as ProgressEvent);
        this.upload.onload?.();
      }
      abort() {
        this.aborted = true;
        this.onabort?.();
      }
    }
    let activeStageBXhr: ServerConvertingXhr | null = null;
    vi.stubGlobal('XMLHttpRequest', ServerConvertingXhr);
    const acStageB = new AbortController();
    const pendingStageB = client.uploadDrawingWithAssets(new Blob(['hello']), 'stage-b.dxf', [], {
      signal: acStageB.signal,
      onUploadProgress: () => {},
    });
    expect(activeStageBXhr).not.toBeNull();
    acStageB.abort();
    expect((activeStageBXhr as ServerConvertingXhr | null)?.aborted).toBe(false);
    // Simulate server finishing conversion and returning 201 Created.
    (activeStageBXhr as ServerConvertingXhr).status = 201;
    (activeStageBXhr as ServerConvertingXhr).responseText = JSON.stringify(
      makeDetail('doc-late-rollback'),
    );
    (activeStageBXhr as ServerConvertingXhr).onload?.();
    const lateDetail = await pendingStageB;
    expect(lateDetail.docId).toBe('doc-late-rollback');
    expect(acStageB.signal.aborted).toBe(true);

    // Abort AFTER upload body sent + server returns 400 (nothing persisted) -> rejects AbortError
    const acStageBErr = new AbortController();
    const pendingStageBErr = client.uploadDrawingWithAssets(new Blob(['hello']), 'bad.dxf', [], {
      signal: acStageBErr.signal,
      onUploadProgress: () => {},
    });
    acStageBErr.abort();
    (activeStageBXhr as ServerConvertingXhr).status = 400;
    (activeStageBXhr as ServerConvertingXhr).responseText = JSON.stringify({ message: 'bad dxf' });
    (activeStageBXhr as ServerConvertingXhr).onload?.();
    await expect(pendingStageBErr).rejects.toMatchObject({ name: 'AbortError' });

    client.dispose();
  });

  it('deleteDrawing resolves on 204/200/404 and throws on 401/403/500', async () => {
    const statuses = [204, 200, 404, 401, 403, 500];
    let idx = 0;
    const methods: string[] = [];
    const fetchImpl: typeof fetch = async (_url, init) => {
      methods.push(init?.method ?? '');
      const status = statuses[idx++]!;
      if (status === 204) {
        return new Response(null, { status: 204 });
      }
      return new Response(JSON.stringify({ message: `status-${status}` }), {
        status,
        headers: { 'Content-Type': 'application/json' },
      });
    };

    const client = new XCadClient({ baseUrl: 'http://127.0.0.1:8090', fetchImpl });
    await expect(client.deleteDrawing('doc-a')).resolves.toBeUndefined();
    await expect(client.deleteDrawing('doc-b')).resolves.toBeUndefined();
    await expect(client.deleteDrawing('doc-c')).resolves.toBeUndefined();
    await expect(client.deleteDrawing('doc-d')).rejects.toThrow('status-401 (HTTP 401)');
    await expect(client.deleteDrawing('doc-e')).rejects.toThrow('status-403 (HTTP 403)');
    await expect(client.deleteDrawing('doc-f')).rejects.toThrow('status-500 (HTTP 500)');
    expect(methods).toEqual(['DELETE', 'DELETE', 'DELETE', 'DELETE', 'DELETE', 'DELETE']);

    client.dispose();
  });

  it('uploadDrawingThumbnail and fetchDrawingThumbnailBlob handle auth headers & same-origin guard', async () => {
    const requests: Array<{ url: string; method: string; headers: Record<string, string> }> = [];
    const pngBytes = new Uint8Array([0x89, 0x50, 0x4e, 0x47]);
    const fetchImpl: typeof fetch = async (input, init) => {
      const headers = (init?.headers ?? {}) as Record<string, string>;
      requests.push({ url: String(input), method: init?.method ?? 'GET', headers });
      if (init?.method === 'PUT') {
        const dto: DrawingThumbnailUploadDto = {
          docId: 'doc-9',
          thumbnailHashHex: '0011223344556677',
          thumbnailUrl: '/api/v1/drawings/doc-9/thumbnail?v=0011223344556677',
        };
        return new Response(JSON.stringify(dto), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      return new Response(pngBytes, { status: 200, headers: { 'Content-Type': 'image/png' } });
    };

    const client = new XCadClient({
      baseUrl: 'https://cad.example.com',
      authToken: 'secret-tok',
      fetchImpl,
    });

    const summary: DrawingSummaryDto = {
      docId: 'doc-9',
      title: 'arch.dwg',
      latestRevId: 'rev-1',
      createdAtMs: 1,
      updatedAtMs: 2,
      thumbnailUrl: '/api/v1/drawings/doc-9/thumbnail?v=0011223344556677',
    };
    expect(summary.thumbnailUrl).toContain('/thumbnail?v=');

    const uploaded = await client.uploadDrawingThumbnail('doc-9', new Blob([pngBytes], { type: 'image/png' }));
    expect(uploaded.thumbnailHashHex).toBe('0011223344556677');
    expect(requests[0]?.method).toBe('PUT');
    expect(requests[0]?.headers['Content-Type']).toBe('image/png');
    expect(requests[0]?.headers['Authorization']).toBe('Bearer secret-tok');

    // Same-origin relative URL sends Authorization: Bearer
    const blobSame = await client.fetchDrawingThumbnailBlob(uploaded.thumbnailUrl);
    expect(blobSame.size).toBe(4);
    expect(requests[1]?.headers['Accept']).toBe('image/*');
    expect(requests[1]?.headers['Authorization']).toBe('Bearer secret-tok');

    // Cross-origin URL MUST NOT leak Authorization: Bearer
    await client.fetchDrawingThumbnailBlob('https://cdn.other.example/thumb.png');
    expect(requests[2]?.headers['Accept']).toBe('image/*');
    expect(requests[2]?.headers['Authorization']).toBeUndefined();

    client.dispose();
  });

  it('preserves created docId on mid-flight fetch cancellation and isolates rollback deleter credentials across setAuthToken', async () => {
    let resolveServerPost!: (res: Response) => void;
    const deleteHeaders: Array<string | undefined> = [];
    const fetchImpl: typeof fetch = async (input, init) => {
      const url = String(input);
      if (init?.method === 'DELETE' && url.includes('/api/v1/drawings/')) {
        const hdrs = (init.headers ?? {}) as Record<string, string>;
        deleteHeaders.push(hdrs['Authorization']);
        return new Response(null, { status: 204 });
      }
      return new Promise<Response>((res) => {
        resolveServerPost = res;
      });
    };

    const client = new XCadClient({
      baseUrl: 'https://cad.example.com',
      authToken: 'tenant-a-token',
      fetchImpl,
    });
    const rollbackTenantA = client.createDrawingRollbackDeleter();

    // 1. Mid-flight abort on fetch path still returns 201 DrawingDetailDto so caller can DELETE docId
    const ac201 = new AbortController();
    const pending201 = client.uploadDrawingWithAssets(new Blob(['0\nEOF\n']), 'late-fetch.dxf', [], {
      signal: ac201.signal,
    });
    ac201.abort();
    resolveServerPost(
      new Response(JSON.stringify(makeDetail('doc-fetch-late-201')), {
        status: 201,
        headers: { 'Content-Type': 'application/json' },
      }),
    );
    const lateDetail = await pending201;
    expect(lateDetail.docId).toBe('doc-fetch-late-201');

    // Switch client credentials to Tenant B -> rollback deleter MUST still use Tenant A's token!
    client.setAuthToken('tenant-b-token');
    await rollbackTenantA(lateDetail.docId);
    expect(deleteHeaders).toEqual(['Bearer tenant-a-token']);

    // 2. Mid-flight abort on fetch path when server returns 400 (nothing persisted) rejects AbortError
    const ac400 = new AbortController();
    const pending400 = client.uploadDrawingWithAssets(new Blob(['bad']), 'bad.dxf', [], {
      signal: ac400.signal,
    });
    ac400.abort();
    resolveServerPost(
      new Response(JSON.stringify({ message: 'invalid dxf' }), {
        status: 400,
        headers: { 'Content-Type': 'application/json' },
      }),
    );
    await expect(pending400).rejects.toMatchObject({ name: 'AbortError' });

    client.dispose();
  });

  it('uploadRevision supports XHR progress & AbortSignal and deleteRevision handles 204/200/404 idempotently', async () => {
    const sentHeaders: Record<string, string> = {};
    let capturedMethod = '';
    let capturedUrl = '';
    let activeXhr: FakeRevXhr | null = null;

    class FakeRevXhr {
      status = 0;
      responseText = '';
      aborted = false;
      upload: {
        onprogress: ((ev: ProgressEvent) => void) | null;
        onload: (() => void) | null;
      } = { onprogress: null, onload: null };
      onload: (() => void) | null = null;
      onerror: (() => void) | null = null;
      onabort: (() => void) | null = null;

      open(method: string, url: string) {
        capturedMethod = method;
        capturedUrl = url;
        activeXhr = this;
      }
      setRequestHeader(k: string, v: string) {
        sentHeaders[k] = v;
      }
      send() {
        queueMicrotask(() => {
          if (this.aborted) return;
          this.upload.onprogress?.({
            lengthComputable: true,
            loaded: 64,
            total: 128,
          } as ProgressEvent);
          this.upload.onprogress?.({
            lengthComputable: true,
            loaded: 128,
            total: 128,
          } as ProgressEvent);
          this.upload.onload?.();
          this.status = 201;
          this.responseText = JSON.stringify({
            ...makeDetail('doc-rev'),
            revId: 'rev-2',
            revNo: 2,
            fileSizeBytes: 128,
          });
          this.onload?.();
        });
      }
      abort() {
        this.aborted = true;
        this.onabort?.();
      }
    }

    vi.stubGlobal('XMLHttpRequest', FakeRevXhr);
    const xhrClient = new XCadClient({
      baseUrl: 'https://cad.example.com',
      authToken: 'tok-rev',
    });

    const events: Array<[number, number]> = [];
    const uploaded = await xhrClient.uploadRevision(
      'doc-rev',
      new Blob(['0\nEOF\n']),
      'plan-v2.dxf',
      [],
      {
        onUploadProgress: (loaded, total) => events.push([loaded, total]),
      },
    );
    expect(capturedMethod).toBe('POST');
    expect(capturedUrl).toBe('https://cad.example.com/api/v1/drawings/doc-rev/revisions');
    expect(sentHeaders['Authorization']).toBe('Bearer tok-rev');
    expect(events).toEqual([
      [64, 128],
      [128, 128],
    ]);
    expect(uploaded.revId).toBe('rev-2');
    expect(uploaded.fileSizeBytes).toBe(128);

    // Pre-aborted signal rejects AbortError without sending XHR
    const preAbort = new AbortController();
    preAbort.abort();
    activeXhr = null;
    await expect(
      xhrClient.uploadRevision('doc-rev', new Blob(['x']), 'x.dxf', undefined, {
        signal: preAbort.signal,
      }),
    ).rejects.toMatchObject({ name: 'AbortError' });
    expect(activeXhr).toBeNull();
    xhrClient.dispose();

    // deleteRevision: 204/200/404 -> resolve, 409/403/500 -> throw readable error
    const statuses = [204, 200, 404, 409, 403, 500];
    let idx = 0;
    const calls: Array<{ url: string; method: string }> = [];
    const fetchImpl: typeof fetch = async (input, init) => {
      calls.push({ url: String(input), method: init?.method ?? 'GET' });
      const status = statuses[idx++]!;
      if (status === 204) {
        return new Response(null, { status: 204 });
      }
      return new Response(JSON.stringify({ message: `rev-status-${status}` }), {
        status,
        headers: { 'Content-Type': 'application/json' },
      });
    };

    const delClient = new XCadClient({ baseUrl: 'https://cad.example.com', fetchImpl });
    await expect(delClient.deleteRevision('doc-rev', 'rev-2')).resolves.toBeUndefined();
    await expect(delClient.deleteRevision('doc-rev', 'rev-2')).resolves.toBeUndefined();
    await expect(delClient.deleteRevision('doc-rev', 'rev-missing')).resolves.toBeUndefined();
    await expect(delClient.deleteRevision('doc-rev', 'rev-1')).rejects.toThrow(
      'rev-status-409 (HTTP 409)',
    );
    await expect(delClient.deleteRevision('doc-rev', 'rev-3')).rejects.toThrow(
      'rev-status-403 (HTTP 403)',
    );
    await expect(delClient.deleteRevision('doc-rev', 'rev-4')).rejects.toThrow(
      'rev-status-500 (HTTP 500)',
    );
    expect(calls[0]).toEqual({
      url: 'https://cad.example.com/api/v1/drawings/doc-rev/revisions/rev-2',
      method: 'DELETE',
    });
    delClient.dispose();

    // createRevisionRollbackDeleter snapshots tenant auth headers across setAuthToken() + dispose()
    // and forwards X-XCad-Rollback-Token when provided.
    const capturedHeaders: Array<{ auth: string; rollback: string | null }> = [];
    const tenantClient = new XCadClient({
      baseUrl: 'https://cad.example.com',
      authToken: 'tenant-a-token',
      fetchImpl: async (_input, init) => {
        const hdrs = new Headers(init?.headers);
        capturedHeaders.push({
          auth: hdrs.get('Authorization') ?? '',
          rollback: hdrs.get('X-XCad-Rollback-Token'),
        });
        return new Response(null, { status: 204 });
      },
    });
    const rollbackDoc = tenantClient.createDrawingRollbackDeleter();
    const rollbackRev = tenantClient.createRevisionRollbackDeleter();
    tenantClient.setAuthToken('tenant-b-token');
    tenantClient.dispose();
    await expect(rollbackDoc('doc-staged', undefined, 'rb1.doc-tok')).resolves.toBeUndefined();
    await expect(
      rollbackRev('doc-rev', 'rev-staged', undefined, 'rb1.rev-tok'),
    ).resolves.toBeUndefined();
    expect(capturedHeaders).toEqual([
      { auth: 'Bearer tenant-a-token', rollback: 'rb1.doc-tok' },
      { auth: 'Bearer tenant-a-token', rollback: 'rb1.rev-tok' },
    ]);
  });
});
