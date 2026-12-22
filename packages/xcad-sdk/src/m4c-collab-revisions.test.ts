import { describe, expect, it, vi } from 'vitest';
import {
  XCF_HEADER_BYTES,
  XCF_MODE_COMPACT,
  XCF_MODE_PROGRESSIVE_LOD0,
  computeXcfRawChecksumParts,
} from 'xcad-wasm-worker';
import {
  AnnotationConflictError,
  DEFAULT_MARKUP_STYLE,
  MarkupSessionManager,
  XCadClient,
  XCadViewer,
  createLocalAnnotation,
  type DrawingDetailDto,
} from './index.js';

function align8(n: number): number {
  return (n + 7) & ~7;
}

async function buildXcf(
  mode: number,
  chunks: Array<{ tag: string; payload: Uint8Array }>,
): Promise<{ buffer: ArrayBuffer; etagHex: string }> {
  let rawLen = 0;
  for (const c of chunks) rawLen += 8 + align8(c.payload.byteLength);
  const raw = new Uint8Array(rawLen);
  const rdv = new DataView(raw.buffer);
  let off = 0;
  for (const c of chunks) {
    for (let i = 0; i < 4; i += 1) raw[off + i] = c.tag.charCodeAt(i);
    rdv.setUint32(off + 4, c.payload.byteLength, true);
    raw.set(c.payload, off + 8);
    off += 8 + align8(c.payload.byteLength);
  }
  const hdr = new Uint8Array(XCF_HEADER_BYTES);
  const hdv = new DataView(hdr.buffer);
  hdr.set([0x58, 0x43, 0x46, 0x31], 0);
  hdv.setUint16(4, 1, true);
  hdv.setUint16(6, mode & 0x0f, true);
  hdv.setUint32(8, chunks.length, true);
  hdv.setUint32(12, rawLen, true);
  const [lo, hi] = await computeXcfRawChecksumParts(hdr, raw);
  hdv.setUint32(16, lo, true);
  hdv.setUint32(20, hi, true);
  const etagHex = `${(hi >>> 0).toString(16).padStart(8, '0')}${(lo >>> 0).toString(16).padStart(8, '0')}`;
  const out = new Uint8Array(XCF_HEADER_BYTES + rawLen);
  out.set(hdr, 0);
  out.set(raw, XCF_HEADER_BYTES);
  return { buffer: out.buffer, etagHex };
}

function makeHead(): Uint8Array {
  const buf = new Uint8Array(64);
  const dv = new DataView(buf.buffer);
  dv.setFloat64(0, 0, true);
  dv.setFloat64(8, 0, true);
  dv.setFloat64(16, 100, true);
  dv.setFloat64(24, 100, true);
  dv.setFloat64(32, 0, true);
  dv.setFloat64(40, 0, true);
  dv.setFloat32(48, 1, true);
  dv.setUint16(52, 4, true);
  buf[54] = 1;
  return buf;
}

function makeTil0Entry(tileId: number, etagHex: string): Uint8Array {
  const buf = new Uint8Array(48);
  const dv = new DataView(buf.buffer);
  dv.setFloat32(0, 0, true);
  dv.setFloat32(4, 0, true);
  dv.setFloat32(8, 100, true);
  dv.setFloat32(12, 100, true);
  dv.setUint16(16, tileId, true);
  dv.setUint32(20, 1, true);
  const hi = Number.parseInt(etagHex.slice(0, 8), 16) >>> 0;
  const lo = Number.parseInt(etagHex.slice(8, 16), 16) >>> 0;
  dv.setUint32(32, lo, true);
  dv.setUint32(36, hi, true);
  return buf;
}

function makeMockCanvas(): HTMLCanvasElement {
  const glMock: Record<string, unknown> = {
    VERTEX_SHADER: 0x8b31,
    FRAGMENT_SHADER: 0x8b30,
    COMPILE_STATUS: 0x8b81,
    LINK_STATUS: 0x8b82,
    ARRAY_BUFFER: 0x8892,
    STATIC_DRAW: 0x88e4,
    DYNAMIC_DRAW: 0x88e8,
    UNIFORM_BUFFER: 0x8a11,
    FRAMEBUFFER: 0x8d40,
    READ_FRAMEBUFFER: 0x8ca8,
    DRAW_FRAMEBUFFER: 0x8ca9,
    RENDERBUFFER: 0x8d41,
    COLOR_ATTACHMENT0: 0x8ce0,
    DEPTH_STENCIL_ATTACHMENT: 0x821a,
    DEPTH24_STENCIL8: 0x88f0,
    RGBA8: 0x8058,
    RGBA: 0x1908,
    UNSIGNED_BYTE: 0x1401,
    FLOAT: 0x1406,
    UNSIGNED_INT: 0x1405,
    TEXTURE_2D: 0x0de1,
    TEXTURE_2D_ARRAY: 0x8c1a,
    TEXTURE0: 0x84c0,
    TEXTURE_MIN_FILTER: 0x2801,
    TEXTURE_MAG_FILTER: 0x2800,
    TEXTURE_WRAP_S: 0x2802,
    TEXTURE_WRAP_T: 0x2803,
    LINEAR: 0x2601,
    NEAREST: 0x2600,
    CLAMP_TO_EDGE: 0x812f,
    COLOR_BUFFER_BIT: 0x4000,
    DEPTH_BUFFER_BIT: 0x0100,
    STENCIL_BUFFER_BIT: 0x0400,
    DEPTH_TEST: 0x0b71,
    STENCIL_TEST: 0x0b90,
    BLEND: 0x0be2,
    SCISSOR_TEST: 0x0c11,
    LEQUAL: 0x0203,
    ALWAYS: 0x0207,
    EQUAL: 0x0202,
    NOTEQUAL: 0x0205,
    KEEP: 0x1e00,
    REPLACE: 0x1e01,
    INVERT: 0x150a,
    SRC_ALPHA: 0x0302,
    ONE_MINUS_SRC_ALPHA: 0x0303,
    TRIANGLES: 0x0004,
    LINES: 0x0001,
    MAX_SAMPLES: 0x8d57,
    UNPACK_ALIGNMENT: 0x0cf5,
    getParameter: (p: number) => (p === 0x8d57 ? 0 : 4096),
    getExtension: () => null,
    createShader: () => ({}),
    shaderSource: () => {},
    compileShader: () => {},
    getShaderParameter: () => true,
    getShaderInfoLog: () => '',
    deleteShader: () => {},
    createProgram: () => ({}),
    attachShader: () => {},
    linkProgram: () => {},
    getProgramParameter: () => true,
    getProgramInfoLog: () => '',
    deleteProgram: () => {},
    useProgram: () => {},
    getUniformLocation: () => ({}),
    getUniformBlockIndex: () => 0,
    uniformBlockBinding: () => {},
    uniform1i: () => {},
    uniform1f: () => {},
    uniform2f: () => {},
    uniform3f: () => {},
    uniform4f: () => {},
    uniformMatrix3fv: () => {},
    createBuffer: () => ({}),
    deleteBuffer: () => {},
    bindBuffer: () => {},
    bindBufferBase: () => {},
    bufferData: () => {},
    bufferSubData: () => {},
    createVertexArray: () => ({}),
    deleteVertexArray: () => {},
    bindVertexArray: () => {},
    enableVertexAttribArray: () => {},
    vertexAttribPointer: () => {},
    vertexAttribIPointer: () => {},
    vertexAttribDivisor: () => {},
    drawArrays: () => {},
    drawArraysInstanced: () => {},
    isContextLost: () => false,
    texSubImage2D: () => {},
    texImage3D: () => {},
    createTexture: () => ({}),
    deleteTexture: () => {},
    activeTexture: () => {},
    bindTexture: () => {},
    texParameteri: () => {},
    texStorage3D: () => {},
    texSubImage3D: () => {},
    texImage2D: () => {},
    pixelStorei: () => {},
    createFramebuffer: () => ({}),
    deleteFramebuffer: () => {},
    bindFramebuffer: () => {},
    createRenderbuffer: () => ({}),
    deleteRenderbuffer: () => {},
    bindRenderbuffer: () => {},
    renderbufferStorage: () => {},
    renderbufferStorageMultisample: () => {},
    framebufferRenderbuffer: () => {},
    framebufferTexture2D: () => {},
    blitFramebuffer: () => {},
    viewport: () => {},
    scissor: () => {},
    clearColor: () => {},
    clearDepth: () => {},
    clearStencil: () => {},
    clear: () => {},
    enable: () => {},
    disable: () => {},
    depthMask: () => {},
    depthFunc: () => {},
    stencilMask: () => {},
    stencilFunc: () => {},
    stencilOp: () => {},
    colorMask: () => {},
    blendFunc: () => {},
    readPixels: () => {},
  };
  return {
    width: 640,
    height: 480,
    clientWidth: 640,
    clientHeight: 480,
    getContext: () => glMock,
    getBoundingClientRect: () => ({
      left: 0,
      top: 0,
      width: 640,
      height: 480,
      right: 640,
      bottom: 480,
    }),
    addEventListener: () => {},
    removeEventListener: () => {},
    setPointerCapture: () => {},
    releasePointerCapture: () => {},
  } as unknown as HTMLCanvasElement;
}

function makeWireAnnotation(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    annotationId: 'ann-1',
    docId: 'doc-1',
    createdRevId: 'rev-1',
    anchoredRevId: 'rev-1',
    layoutName: 'Model',
    kind: 'rect',
    anchorMode: 'entity',
    entityHandleHex: '0000000000001a2b',
    viewportId: 0,
    entityGeomHash32: 42,
    entityBboxWcs: [0, 0, 10, 10],
    anchorWcs: [5, 5],
    geometry: { params: [0, 0, 10, 10] },
    style: { ...DEFAULT_MARKUP_STYLE },
    contentText: '初版意见',
    status: 'open',
    severity: 'major',
    assignee: '张工',
    authorSub: 'rev-1',
    authorName: '王审图',
    authorRole: 'reviewer',
    snapshotHashHex: '0123456789abcdef',
    itemRev: 2,
    createdAtMs: 100,
    updatedAtMs: 200,
    replies: [],
    ...overrides,
  };
}

describe('M4c XCadClient revisions, replies, reanchor, snapshots & 409 conflicts', () => {
  it('supports getDrawing(docId, revId), listRevisions, uploadRevision, and authenticated snapshot upload/fetch', async () => {
    const calls: Array<{ url: string; method: string; headers: Record<string, string> }> = [];
    const mockFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      const method = init?.method ?? 'GET';
      const headers = (init?.headers ?? {}) as Record<string, string>;
      calls.push({ url, method, headers });

      if (url.endsWith('/api/v1/drawings/doc-1/revisions') && method === 'GET') {
        return new Response(
          JSON.stringify([
            {
              revId: 'rev-2',
              docId: 'doc-1',
              revNo: 2,
              sourceSha256: 'sha2',
              sourceFormat: 'dxf',
              status: 'ready',
              createdAtMs: 200,
              fileSizeBytes: 2048,
            },
            {
              revId: 'rev-1',
              docId: 'doc-1',
              revNo: 1,
              sourceSha256: 'sha1',
              sourceFormat: 'dxf',
              status: 'ready',
              createdAtMs: 100,
              fileSizeBytes: 1024,
            },
          ]),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
      if (url.endsWith('/api/v1/drawings/doc-1/revisions') && method === 'POST') {
        return new Response(
          JSON.stringify({
            docId: 'doc-1',
            title: 'plan.dxf',
            revId: 'rev-2',
            revNo: 2,
            sourceSha256: 'sha2',
            sourceFormat: 'dxf',
            status: 'ready',
            createdAtMs: 200,
            fileSizeBytes: 2048,
            layouts: [],
          }),
          { status: 201, headers: { 'Content-Type': 'application/json' } },
        );
      }
      if (url.includes('/api/v1/drawings/doc-1?revId=rev-1')) {
        return new Response(
          JSON.stringify({
            docId: 'doc-1',
            title: 'plan.dxf',
            revId: 'rev-1',
            revNo: 1,
            sourceSha256: 'sha1',
            sourceFormat: 'dxf',
            status: 'ready',
            createdAtMs: 100,
            layouts: [],
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
      if (url.endsWith('/api/v1/drawings/doc-1/revisions/rev-2') && method === 'DELETE') {
        return new Response(null, { status: 204 });
      }
      if (url.endsWith('/api/v1/drawings/doc-1/snapshots') && method === 'POST') {
        return new Response(
          JSON.stringify({
            snapshotHashHex: '0123456789abcdef',
            mimeType: 'image/png',
            width: 320,
            height: 240,
            url: '/api/v1/drawings/doc-1/snapshots/0123456789abcdef',
          }),
          { status: 201, headers: { 'Content-Type': 'application/json' } },
        );
      }
      if (url.endsWith('/api/v1/drawings/doc-1/snapshots/0123456789abcdef') && method === 'GET') {
        return new Response(new Uint8Array([0x89, 0x50, 0x4e, 0x47]), {
          status: 200,
          headers: { 'Content-Type': 'image/png' },
        });
      }
      return new Response('Not Found', { status: 404 });
    }) as unknown as typeof fetch;

    const client = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      authToken: 'signed-bearer-token',
      fetchImpl: mockFetch,
    });

    const hist = await client.getDrawing('doc-1', 'rev-1');
    expect(hist.revId).toBe('rev-1');
    expect(hist.revNo).toBe(1);

    const revs = await client.listRevisions('doc-1');
    expect(revs.map((r) => r.revNo)).toEqual([2, 1]);
    expect(revs.map((r) => r.fileSizeBytes)).toEqual([2048, 1024]);

    const revProgress: Array<[number, number]> = [];
    const uploaded = await client.uploadRevision(
      'doc-1',
      new Blob(['0\nEOF\n'], { type: 'application/dxf' }),
      'plan_v2.dxf',
      undefined,
      {
        onUploadProgress: (loaded, total) => revProgress.push([loaded, total]),
      },
    );
    expect(uploaded.revNo).toBe(2);
    expect(uploaded.fileSizeBytes).toBe(2048);
    expect(revProgress).toEqual([[6, 6]]);

    await expect(client.deleteRevision('doc-1', 'rev-2')).resolves.toBeUndefined();
    const delRevCall = calls.find(
      (c) => c.url.endsWith('/api/v1/drawings/doc-1/revisions/rev-2') && c.method === 'DELETE',
    );
    expect(delRevCall?.headers['Authorization']).toBe('Bearer signed-bearer-token');

    const snap = await client.uploadSnapshot('doc-1', new Blob([new Uint8Array([0x89, 0x50])], { type: 'image/png' }));
    expect(snap.snapshotHashHex).toBe('0123456789abcdef');
    expect(snap.width).toBe(320);

    const blob = await client.fetchSnapshotBlob('doc-1', '0123456789abcdef');
    expect(blob.size).toBe(4);
    const snapGetCall = calls.find((c) => c.url.endsWith('/snapshots/0123456789abcdef') && c.method === 'GET');
    expect(snapGetCall?.headers['Authorization']).toBe('Bearer signed-bearer-token');
  });

  it('throws structured AnnotationConflictError on HTTP 409 for patchAnnotation, addAnnotationReply, and reanchorAnnotation', async () => {
    const mockFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.endsWith('/replies')) {
        return new Response(
          JSON.stringify({
            annotation: makeWireAnnotation({ status: 'resolved', itemRev: 3 }),
            reply: {
              replyId: 'rep-1',
              annotationId: 'ann-1',
              authorSub: 'des-1',
              authorName: '李设计',
              authorRole: 'designer',
              body: '已修改配筋',
              statusTransition: 'resolved',
              createdAtMs: 300,
            },
          }),
          { status: 201, headers: { 'Content-Type': 'application/json' } },
        );
      }
      if (url.endsWith('/reanchor')) {
        const parsed = JSON.parse(String(init?.body ?? '{}')) as { targetRevId?: string };
        if (parsed.targetRevId === 'rev-building') {
          return new Response(
            JSON.stringify({ status: 'building', driftPending: true, message: 'Still building' }),
            { status: 202, headers: { 'Content-Type': 'application/json' } },
          );
        }
        return new Response(
          JSON.stringify(makeWireAnnotation({ anchoredRevId: 'rev-2', itemRev: 4 })),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
      return new Response(
        JSON.stringify({
          error: 'conflict',
          message: 'Concurrent edit conflict on content_text',
          latest: makeWireAnnotation({ contentText: '远端最新意见', itemRev: 5 }),
          conflictingFields: ['content_text'],
          deleted: false,
        }),
        { status: 409, headers: { 'Content-Type': 'application/json' } },
      );
    }) as unknown as typeof fetch;

    const client = new XCadClient({ baseUrl: 'http://127.0.0.1:8090', fetchImpl: mockFetch });

    const replyRes = await client.addAnnotationReply('doc-1', 'ann-1', {
      body: '已修改配筋',
      statusTransition: 'resolved',
      baseRev: 2,
    });
    expect(replyRes.annotation.status).toBe('resolved');
    expect(replyRes.reply.body).toBe('已修改配筋');

    const pending = await client.reanchorAnnotation('doc-1', 'ann-1', {
      targetRevId: 'rev-building',
      baseRev: 3,
    });
    expect('driftPending' in pending && pending.driftPending).toBe(true);

    const snapped = await client.reanchorAnnotation('doc-1', 'ann-1', {
      targetRevId: 'rev-2',
      baseRev: 3,
    });
    expect('anchoredRevId' in snapped && snapped.anchoredRevId).toBe('rev-2');

    let caught: unknown = null;
    try {
      await client.patchAnnotation('doc-1', 'ann-1', {
        baseRev: 2,
        patch: { contentText: '本地冲突修改' },
      });
    } catch (err) {
      caught = err;
    }
    expect(caught).toBeInstanceOf(AnnotationConflictError);
    const conflict = caught as AnnotationConflictError;
    expect(conflict.status).toBe(409);
    expect(conflict.conflictingFields).toEqual(['content_text']);
    expect(conflict.latest.contentText).toBe('远端最新意见');
    expect(conflict.latest.itemRev).toBe(5);
    expect(conflict.deleted).toBe(false);
  });
});

describe('M4c XCadViewer historical revision isolation', () => {
  it('queries client.getDrawing(docId, revId) during reloadSceneForDrift and Compact encoder upgrade polling', async () => {
    const lod0 = await buildXcf(XCF_MODE_PROGRESSIVE_LOD0, [
      { tag: 'HEAD', payload: makeHead() },
      { tag: 'TIL0', payload: makeTil0Entry(0, 'deadbeef00000001') },
    ]);
    const compactV1 = await buildXcf(XCF_MODE_COMPACT, [{ tag: 'HEAD', payload: makeHead() }]);

    const requestedUrls: string[] = [];
    const makeDetail = (revId: string, layoutId: string, etag: string, encVer: number): DrawingDetailDto => ({
      docId: 'doc-hist',
      title: 'hist.dxf',
      revId,
      revNo: 1,
      sourceSha256: 'sha1',
      sourceFormat: 'dxf',
      status: 'ready',
      createdAtMs: 1,
      layouts: [
        {
          layoutId,
          layoutIndex: 0,
          name: 'Model',
          isPaper: false,
          primCount: 1,
          xcfRawLen: compactV1.buffer.byteLength,
          xcfStoredLen: compactV1.buffer.byteLength,
          etag,
          layoutGeneration: 1,
          encoderVersion: encVer,
          xcfUrl: `/api/v1/drawings/doc-hist/layouts/${layoutId}/xcf`,
        },
      ],
    });

    const client = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      fetchImpl: async (input) => {
        const url = String(input);
        requestedUrls.push(url);
        if (url.includes('/api/v1/drawings/doc-hist?revId=rev-v1')) {
          return new Response(
            JSON.stringify(makeDetail('rev-v1', 'lay-v1', lod0.etagHex, 2)),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.includes('/api/v1/drawings/doc-hist?revId=rev-v1-compact')) {
          return new Response(
            JSON.stringify(makeDetail('rev-v1-compact', 'lay-c1', compactV1.etagHex, 2)),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        if (url.includes('/tiles/0')) {
          return new Response('Not Found', { status: 404 });
        }
        if (url.endsWith('/xcf')) {
          return new Response(compactV1.buffer.slice(0), { status: 200 });
        }
        return new Response('Not Found', { status: 404 });
      },
    });

    const viewer = new XCadViewer(makeMockCanvas(), { client, disableWorker: true });
    await viewer.loadSceneBuffer('doc-hist:lay-v1', lod0.buffer.slice(0), {
      docId: 'doc-hist',
      revId: 'rev-v1',
      layoutId: 'lay-v1',
      etag: lod0.etagHex,
      layoutGeneration: 1,
      encoderVersion: 2,
      client,
    });

    await viewer.loadSceneBuffer('doc-hist:lay-c1', compactV1.buffer.slice(0), {
      docId: 'doc-hist',
      revId: 'rev-v1-compact',
      layoutId: 'lay-c1',
      etag: compactV1.etagHex,
      layoutGeneration: 1,
      encoderVersion: 1,
      client,
      activate: false,
    });

    await new Promise((r) => setTimeout(r, 360));
    expect(requestedUrls.some((u) => u.includes('/api/v1/drawings/doc-hist?revId=rev-v1'))).toBe(true);
    expect(requestedUrls.some((u) => u.includes('/api/v1/drawings/doc-hist?revId=rev-v1-compact'))).toBe(
      true,
    );
    expect(requestedUrls.some((u) => u.endsWith('/api/v1/drawings/doc-hist'))).toBe(false);

    viewer.dispose();
    client.dispose();
  });

  it('preserves drag startItemRev in MarkupSessionManager.commitGripDrag even if itemRev mutates mid-drag', async () => {
    const manager = new MarkupSessionManager();
    await manager.ensureReady();
    const ann = createLocalAnnotation({
      annotationId: 'ann-drag-rev',
      docId: 'doc-1',
      layoutName: 'Model',
      kind: 'rect',
      params: [0, 0, 100, 100],
    });
    ann.itemRev = 2;
    manager.upsert(ann, false);

    expect(manager.beginGripDrag('ann-drag-rev', 2)).toBe(true);
    expect(manager.getActiveGripDrag()?.startItemRev).toBe(2);

    // Simulate external state advancing itemRev while drag is active
    const live = manager.get('ann-drag-rev')!;
    live.itemRev = 5;

    manager.updateGripDrag(140, 120);
    const commit = manager.commitGripDrag();
    expect(commit).not.toBeNull();
    expect(commit?.baseRev).toBe(2);
    manager.dispose();
  });
});
