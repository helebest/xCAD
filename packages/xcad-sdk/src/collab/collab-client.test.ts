import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  CollabRoomClient,
  DEFAULT_MARKUP_STYLE,
  buildCollabWsUrl,
  captureAnnotationProblemSnapshot,
  cropCanvasesForBboxToPng,
  type AnnotationItem,
  type CadCamera,
  type CollabWebSocketLike,
  type XCadClient,
} from '../index.js';

class MockWebSocket implements CollabWebSocketLike {
  static instances: MockWebSocket[] = [];
  readonly url: string;
  readyState = 0; // CONNECTING
  sent: string[] = [];
  closeCalls: Array<{ code?: number; reason?: string }> = [];
  onopen: ((ev: unknown) => void) | null = null;
  onmessage: ((ev: { data: unknown }) => void) | null = null;
  onclose: ((ev: { code?: number; reason?: string }) => void) | null = null;
  onerror: ((ev: unknown) => void) | null = null;

  constructor(url: string) {
    this.url = url;
    MockWebSocket.instances.push(this);
  }

  send(data: string): void {
    this.sent.push(data);
  }

  close(code?: number, reason?: string): void {
    const entry: { code?: number; reason?: string } = {};
    if (code !== undefined) entry.code = code;
    if (reason !== undefined) entry.reason = reason;
    this.closeCalls.push(entry);
    this.readyState = 3;
    this.onclose?.(entry);
  }

  simulateOpen(): void {
    this.readyState = 1;
    this.onopen?.({});
  }

  simulateMessage(payload: Record<string, unknown>): void {
    this.onmessage?.({ data: JSON.stringify(payload) });
  }

  simulateClose(code = 1006, reason = ''): void {
    this.readyState = 3;
    this.onclose?.({ code, reason });
  }
}

describe('CollabRoomClient (/ws/v1/collab)', () => {
  beforeEach(() => {
    MockWebSocket.instances = [];
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it('connects without token in URL query, sends first-frame hello, and dispatches presence/cursor/grip/annotation/revision/resync events', () => {
    const onPresence = vi.fn();
    const onCursor = vi.fn();
    const onGrip = vi.fn();
    const onAnnotation = vi.fn();
    const onRevision = vi.fn();
    const onResync = vi.fn();

    const collab = new CollabRoomClient({
      baseUrl: 'http://127.0.0.1:8090',
      authToken: 'secret-bearer-123',
      user: { sub: 'u-1', displayName: '张审图' },
      webSocketFactory: (url) => new MockWebSocket(url),
      onPresenceChange: onPresence,
      onCursorMove: onCursor,
      onGripDrag: onGrip,
      onAnnotationEvent: onAnnotation,
      onRevisionUploaded: onRevision,
      onResyncRequired: onResync,
    });

    collab.connect('doc-1', 'Model');
    expect(MockWebSocket.instances.length).toBe(1);
    const ws = MockWebSocket.instances[0]!;
    expect(ws.url).toBe('ws://127.0.0.1:8090/ws/v1/collab');
    expect(ws.url).not.toContain('token');
    expect(ws.url).not.toContain('secret-bearer-123');

    ws.simulateOpen();
    expect(ws.sent.length).toBe(1);
    expect(JSON.parse(ws.sent[0]!)).toEqual({
      type: 'hello',
      token: 'secret-bearer-123',
      docId: 'doc-1',
      layoutName: 'Model',
      user: { sub: 'u-1', displayName: '张审图' },
    });

    ws.simulateMessage({
      type: 'presence.sync',
      clientId: 'c-self',
      docId: 'doc-1',
      layoutName: 'Model',
      users: [
        { clientId: 'c-self', sub: 'u-1', displayName: '张审图', roleLabel: '结构总工' },
        { clientId: 'c-peer', sub: 'u-2', displayName: '李设计', roleLabel: null },
      ],
    });
    expect(collab.getSelfClientId()).toBe('c-self');
    expect(collab.getPeers().map((p) => p.clientId)).toEqual(['c-peer']);
    expect(collab.getPeers()[0]?.roleLabel).toBeNull();
    expect(onPresence).toHaveBeenCalledTimes(1);

    ws.simulateMessage({
      type: 'cursor.move',
      clientId: 'c-peer',
      user: { clientId: 'c-peer', sub: 'u-2', displayName: '李设计', roleLabel: null },
      x: 120.5,
      y: 88.25,
      viewportId: 0,
    });
    expect(onCursor).toHaveBeenCalledWith(
      expect.objectContaining({ clientId: 'c-peer', x: 120.5, y: 88.25, viewportId: 0 }),
    );

    ws.simulateMessage({
      type: 'grip.drag',
      clientId: 'c-peer',
      user: { clientId: 'c-peer', sub: 'u-2', displayName: '李设计', roleLabel: null },
      annotationId: 'ann-7',
      geometry: { params: [0, 0, 20, 20] },
      active: true,
    });
    expect(onGrip).toHaveBeenCalledWith(
      expect.objectContaining({ clientId: 'c-peer', annotationId: 'ann-7', active: true }),
    );

    ws.simulateMessage({
      type: 'annotation.created',
      annotation: {
        annotationId: 'ann-9',
        docId: 'doc-1',
        createdRevId: 'rev-1',
        anchoredRevId: 'rev-1',
        layoutName: 'Model',
        kind: 'rect',
        anchorMode: 'manual_wcs',
        entityHandleHex: '0000000000000000',
        viewportId: 0,
        entityGeomHash32: 0,
        anchorWcs: [1, 2],
        geometry: { params: [1, 2, 10, 12] },
        style: { ...DEFAULT_MARKUP_STYLE },
        contentText: '远端新增',
        status: 'open',
        severity: 'minor',
        assignee: '',
        authorSub: 'u-2',
        authorName: '李设计',
        authorRole: 'designer',
        snapshotHashHex: null,
        itemRev: 1,
        createdAtMs: 100,
        updatedAtMs: 100,
        replies: [],
      },
    });
    expect(onAnnotation).toHaveBeenCalledWith(
      expect.objectContaining({
        type: 'annotation.created',
        annotation: expect.objectContaining({ annotationId: 'ann-9', contentText: '远端新增' }),
      }),
    );

    ws.simulateMessage({
      type: 'revision.uploaded',
      docId: 'doc-1',
      revId: 'rev-2',
      revNo: 2,
    });
    expect(onRevision).toHaveBeenCalledWith({ docId: 'doc-1', revId: 'rev-2', revNo: 2 });

    ws.simulateMessage({ type: 'resync_required', docId: 'doc-1', layoutName: 'Model' });
    expect(onResync).toHaveBeenCalledTimes(1);

    ws.simulateMessage({ type: 'presence.leave', clientId: 'c-peer', docId: 'doc-1', layoutName: 'Model' });
    expect(collab.getPeers()).toEqual([]);

    collab.dispose();
  });

  it('throttles outgoing cursor.move and active grip.drag at 30 Hz and immediately sends grip.drag active=false', () => {
    const collab = new CollabRoomClient({
      baseUrl: 'http://127.0.0.1:8090',
      webSocketFactory: (url) => new MockWebSocket(url),
    });
    collab.connect('doc-1', 'Model');
    const ws = MockWebSocket.instances[0]!;
    ws.simulateOpen();
    ws.sent.length = 0; // clear hello

    // Burst 5 cursor moves within 10ms -> 1 immediate + 1 trailing after 34ms
    collab.sendCursorMove(1, 1);
    collab.sendCursorMove(2, 2);
    collab.sendCursorMove(3, 3);
    collab.sendCursorMove(4, 4);
    collab.sendCursorMove(5, 5);
    expect(ws.sent.length).toBe(1);
    expect(JSON.parse(ws.sent[0]!)).toMatchObject({ type: 'cursor.move', x: 1, y: 1 });

    vi.advanceTimersByTime(35);
    expect(ws.sent.length).toBe(2);
    expect(JSON.parse(ws.sent[1]!)).toMatchObject({ type: 'cursor.move', x: 5, y: 5 });

    // Burst grip.drag active=true then active=false immediately
    ws.sent.length = 0;
    collab.sendGripDrag('ann-1', { params: [0, 0, 10, 10] }, true);
    collab.sendGripDrag('ann-1', { params: [0, 0, 12, 12] }, true);
    expect(ws.sent.length).toBe(1);
    collab.sendGripDrag('ann-1', { params: [0, 0, 15, 15] }, false);
    expect(ws.sent.length).toBe(2);
    expect(JSON.parse(ws.sent[1]!)).toMatchObject({
      type: 'grip.drag',
      annotationId: 'ann-1',
      active: false,
    });

    collab.dispose();
  });

  it('reconnects with exponential backoff on abnormal close and stops permanently on 4401 unauthorized', () => {
    const collab = new CollabRoomClient({
      baseUrl: 'http://127.0.0.1:8090',
      webSocketFactory: (url) => new MockWebSocket(url),
    });
    collab.connect('doc-1', 'Model');
    expect(MockWebSocket.instances.length).toBe(1);

    MockWebSocket.instances[0]!.simulateClose(1006, 'network_drop');
    vi.advanceTimersByTime(399);
    expect(MockWebSocket.instances.length).toBe(1);
    vi.advanceTimersByTime(2);
    expect(MockWebSocket.instances.length).toBe(2);

    // Second drop doubles backoff to 800ms
    MockWebSocket.instances[1]!.simulateClose(1006, 'network_drop');
    vi.advanceTimersByTime(799);
    expect(MockWebSocket.instances.length).toBe(2);
    vi.advanceTimersByTime(2);
    expect(MockWebSocket.instances.length).toBe(3);

    // 4401 stops reconnection permanently
    MockWebSocket.instances[2]!.simulateClose(4401, 'unauthorized');
    vi.advanceTimersByTime(20000);
    expect(MockWebSocket.instances.length).toBe(3);

    collab.dispose();
  });

  it('resolves relative baseUrl against window.location without host spoofing and resyncs on reconnect presence.sync', () => {
    const origWindow = (globalThis as Record<string, unknown>)['window'];
    (globalThis as Record<string, unknown>)['window'] = {
      location: {
        href: 'https://cad.example.com/app/viewer',
        host: 'cad.example.com',
        protocol: 'https:',
      },
    };
    try {
      expect(buildCollabWsUrl('/cad')).toBe('wss://cad.example.com/cad/ws/v1/collab');
      expect(buildCollabWsUrl('/cad/')).toBe('wss://cad.example.com/cad/ws/v1/collab');
      expect(buildCollabWsUrl('https://cad.example.com/sub/?token=secret')).toBe(
        'wss://cad.example.com/sub/ws/v1/collab',
      );
      expect(buildCollabWsUrl('[::1]:8090')).toBe('ws://[::1]:8090/ws/v1/collab');

      // about:blank and file: origins must fall back to http://127.0.0.1:8090/ rather than throwing
      (globalThis as Record<string, unknown>)['window'] = {
        location: { href: 'about:blank', host: '', protocol: 'about:' },
      };
      expect(buildCollabWsUrl('')).toBe('ws://127.0.0.1:8090/ws/v1/collab');
      expect(buildCollabWsUrl('/cad')).toBe('ws://127.0.0.1:8090/cad/ws/v1/collab');
      (globalThis as Record<string, unknown>)['window'] = {
        location: { href: 'file:///C:/app/index.html', host: '', protocol: 'file:' },
      };
      expect(buildCollabWsUrl('')).toBe('ws://127.0.0.1:8090/ws/v1/collab');
    } finally {
      if (origWindow === undefined) {
        delete (globalThis as Record<string, unknown>)['window'];
      } else {
        (globalThis as Record<string, unknown>)['window'] = origWindow;
      }
    }

    const states: string[] = [];
    const onResync = vi.fn();
    const collab = new CollabRoomClient({
      baseUrl: 'http://127.0.0.1:8090',
      webSocketFactory: (url) => new MockWebSocket(url),
      onStateChange: (s) => states.push(s),
      onResyncRequired: onResync,
    });

    collab.connect('doc-r', 'Model');
    const ws1 = MockWebSocket.instances[0]!;
    ws1.simulateOpen();
    // Not connected yet until presence.sync completes!
    expect(collab.getState()).toBe('connecting');

    // Dropping before presence.sync keeps escalating backoff (400ms -> 800ms)
    ws1.simulateClose(1006, 'drop_before_sync');
    vi.advanceTimersByTime(405);
    expect(MockWebSocket.instances.length).toBe(2);
    const ws2 = MockWebSocket.instances[1]!;
    ws2.simulateOpen();
    expect(collab.getState()).toBe('reconnecting');
    ws2.simulateClose(1006, 'drop_again');
    vi.advanceTimersByTime(799);
    expect(MockWebSocket.instances.length).toBe(2);
    vi.advanceTimersByTime(5);
    expect(MockWebSocket.instances.length).toBe(3);

    // Reconnect succeeds once presence.sync arrives -> connected + triggers onResyncRequired!
    const ws3 = MockWebSocket.instances[2]!;
    ws3.simulateOpen();
    ws3.simulateMessage({
      type: 'presence.sync',
      clientId: 'c-self',
      docId: 'doc-r',
      layoutName: 'Model',
      users: [],
    });
    expect(collab.getState()).toBe('connected');
    expect(onResync).toHaveBeenCalledTimes(1);
    expect(onResync).toHaveBeenCalledWith({ docId: 'doc-r', layoutName: 'Model' });

    collab.dispose();
  });

  it('sends empty params on grip.drag active=false and stride-downsamples oversized active grip frames under 48 KiB', () => {
    const collab = new CollabRoomClient({
      baseUrl: 'http://127.0.0.1:8090',
      webSocketFactory: (url) => new MockWebSocket(url),
    });
    collab.connect('doc-cap', 'Model');
    const ws = MockWebSocket.instances[0]!;
    ws.simulateOpen();
    ws.sent.length = 0;

    // 10,000 points (~120+ KiB JSON) -> must stride-downsample under 48 KiB
    const hugeParams: number[] = [0.5];
    for (let i = 0; i < 10000; i += 1) {
      hugeParams.push(i * 1.123456789, i * 0.987654321);
    }
    collab.sendGripDrag('ann-huge', { params: hugeParams }, true);
    expect(ws.sent.length).toBe(1);
    expect(ws.sent[0]!.length).toBeLessThanOrEqual(48 * 1024);
    const parsedActive = JSON.parse(ws.sent[0]!) as { geometry: { params: number[] }; active: boolean };
    expect(parsedActive.active).toBe(true);
    expect(parsedActive.geometry.params.length).toBeLessThan(hugeParams.length);
    expect(parsedActive.geometry.params[0]).toBe(0.5);

    collab.sendGripDrag('ann-huge', { params: hugeParams }, false);
    expect(ws.sent.length).toBe(2);
    expect(JSON.parse(ws.sent[1]!)).toEqual({
      type: 'grip.drag',
      annotationId: 'ann-huge',
      geometry: { params: [] },
      active: false,
    });
    collab.dispose();
  });
});

describe('cropCanvasesForBboxToPng (aspect-preserving edge crop & offscreen guard)', () => {
  it('returns null for offscreen bbox and preserves aspect ratio on partial edge overlap', async () => {
    const drawCalls: Array<number[]> = [];
    const origDocument = (globalThis as Record<string, unknown>)['document'];
    (globalThis as Record<string, unknown>)['document'] = {
      createElement: () => ({
        width: 0,
        height: 0,
        getContext: () => ({
          clearRect: () => {},
          drawImage: (...args: unknown[]) => {
            drawCalls.push(args.slice(1).map(Number));
          },
        }),
        toBlob: (cb: (b: Blob | null) => void) =>
          cb(new Blob([new Uint8Array([0x89, 0x50, 0x4e, 0x47])], { type: 'image/png' })),
      }),
    };

    const camera = {
      viewportWidth: 400,
      viewportHeight: 300,
      worldToScreen: (wx: number, wy: number): [number, number] => [wx, 300 - wy],
    } as unknown as CadCamera;
    const webglCanvas = { width: 400, height: 300 } as unknown as HTMLCanvasElement;

    try {
      // Completely offscreen (including just past canvas edge where minCropPx expansion would overlap) -> null
      const off = await cropCanvasesForBboxToPng(webglCanvas, null, camera, [900, 100, 950, 150], 320, 240);
      expect(off).toBeNull();
      const nearEdgeOff = await cropCanvasesForBboxToPng(
        webglCanvas,
        null,
        camera,
        [405, 100, 415, 110],
        320,
        240,
      );
      expect(nearEdgeOff).toBeNull();
      expect(drawCalls.length).toBe(0);

      // Partially off left edge: bbox [-50, 100, 50, 200] -> source aspect matches dest aspect (no stretching!)
      const partial = await cropCanvasesForBboxToPng(webglCanvas, null, camera, [-50, 100, 50, 200], 320, 240);
      expect(partial).not.toBeNull();
      expect(drawCalls.length).toBe(1);
      const [ix0, _iy0, iw, ih, dx, _dy, dw, dh] = drawCalls[0]!;
      expect(ix0).toBe(0);
      expect(dx).toBeGreaterThan(0);
      // Equal scale in X and Y guarantees zero distortion
      expect(Math.abs(dw! / iw! - dh! / ih!)).toBeLessThan(1e-3);
    } finally {
      if (origDocument === undefined) {
        delete (globalThis as Record<string, unknown>)['document'];
      } else {
        (globalThis as Record<string, unknown>)['document'] = origDocument;
      }
    }
  });
});

describe('captureAnnotationProblemSnapshot (progressive-tile-aware vol=3 helper)', () => {
  it('waits up to 300ms for intersecting tiles, uploads 320x240 PNG, and patches snapshotHashHex with live baseRev', async () => {
    const waitSpy = vi.fn(async () => true);
    const uploadSpy = vi.fn(async () => ({
      snapshotHashHex: 'abcdef0123456789',
      mimeType: 'image/png',
      width: 320,
      height: 240,
      url: '/api/v1/drawings/doc-1/snapshots/abcdef0123456789',
    }));
    const patchSpy = vi.fn(async (_docId: string, _annId: string, payload: unknown) => ({
      annotationId: 'ann-1',
      docId: 'doc-1',
      createdRevId: 'rev-1',
      anchoredRevId: 'rev-1',
      layoutName: 'Model',
      kind: 'rect',
      anchor: {
        mode: 'manual_wcs',
        entityHandleHex: '0000000000000000',
        viewportId: 0,
        entityGeomHash32: 0,
        entityBboxWcs: null,
        anchorWcs: [10, 10],
      },
      geometry: { params: [0, 0, 20, 20] },
      style: { ...DEFAULT_MARKUP_STYLE },
      contentText: '',
      status: 'open',
      severity: 'minor',
      assignee: '',
      authorSub: 'u-1',
      authorName: '审图员',
      authorRole: 'reviewer',
      snapshotHashHex: 'abcdef0123456789',
      itemRev: 4,
      createdAtMs: 1,
      updatedAtMs: 2,
      ...(payload as Record<string, unknown>),
    })) as unknown as XCadClient['patchAnnotation'];

    const fakeBlob = new Blob([new Uint8Array([0x89, 0x50, 0x4e, 0x47])], { type: 'image/png' });
    const result = await captureAnnotationProblemSnapshot({
      docId: 'doc-1',
      annotationId: 'ann-1',
      bboxWcs: [0, 0, 20, 20],
      waitForRegionTilesReady: waitSpy,
      renderCropPng: async (width, height) => {
        expect(width).toBe(320);
        expect(height).toBe(240);
        return fakeBlob;
      },
      client: {
        isDisposed: () => false,
        uploadSnapshot: uploadSpy,
        patchAnnotation: patchSpy,
      } as unknown as Pick<XCadClient, 'isDisposed' | 'uploadSnapshot' | 'patchAnnotation'>,
      getLiveBaseRev: () => 3,
    });

    expect(waitSpy).toHaveBeenCalledWith([0, 0, 20, 20], 300);
    expect(uploadSpy).toHaveBeenCalledWith('doc-1', fakeBlob);
    expect(patchSpy).toHaveBeenCalledWith('doc-1', 'ann-1', {
      baseRev: 3,
      patch: { snapshotHashHex: 'abcdef0123456789' },
    });
    expect(result?.snapshot.snapshotHashHex).toBe('abcdef0123456789');
    expect((result?.annotation as AnnotationItem | undefined)?.itemRev).toBe(4);
  });
});
