import {
  deserializeAnnotationDto,
  deserializeAnnotationReplyDto,
} from '../markup/deserialize.js';
import type {
  AnnotationItem,
  AnnotationReplyItem,
  MarkupGeometry,
  ReviewerRole,
} from '../markup/types.js';

export const COLLAB_THROTTLE_MS = 33; // ~30 Hz
export const COLLAB_WS_CLOSE_UNAUTHORIZED = 4401;
const RECONNECT_INITIAL_MS = 400;
const RECONNECT_MAX_MS = 10_000;

export interface CollabWebSocketLike {
  readonly url: string;
  readonly readyState: number;
  onopen: ((ev: unknown) => void) | null;
  onmessage: ((ev: { data: unknown }) => void) | null;
  onclose: ((ev: { code?: number; reason?: string }) => void) | null;
  onerror: ((ev: unknown) => void) | null;
  send(data: string): void;
  close(code?: number, reason?: string): void;
}

export interface CollabUserOverride {
  sub?: string;
  displayName?: string;
  role?: ReviewerRole;
}

export interface CollabPresenceUser {
  clientId: string;
  sub: string;
  displayName: string;
  role: ReviewerRole;
}

export interface CollabCursorEvent {
  clientId: string;
  user: CollabPresenceUser;
  x: number;
  y: number;
  viewportId: number;
}

export interface CollabGripDragEvent {
  clientId: string;
  user: CollabPresenceUser;
  annotationId: string;
  geometry: MarkupGeometry;
  active: boolean;
}

export type CollabAnnotationEvent =
  | { type: 'annotation.created'; annotation: AnnotationItem }
  | { type: 'annotation.updated'; annotation: AnnotationItem }
  | { type: 'annotation.deleted'; annotationId: string; layoutName: string }
  | { type: 'annotation.cleared'; docId: string; layoutName: string; deletedCount: number }
  | {
      type: 'annotation.replied';
      annotation: AnnotationItem;
      reply: AnnotationReplyItem;
    };

export interface CollabRevisionUploadedEvent {
  docId: string;
  revId: string;
  revNo: number;
}

export type CollabConnectionState =
  | 'disconnected'
  | 'connecting'
  | 'connected'
  | 'reconnecting'
  | 'unauthorized';

export interface CollabRoomClientOptions {
  /** HTTP/HTTPS API base URL (empty string resolves against `window.location`). */
  baseUrl?: string;
  /** Optional Bearer token transmitted ONLY inside the first-frame `hello` JSON payload (never URL query). */
  authToken?: string;
  /** Optional Open-mode user identity transmitted inside the first-frame `hello` JSON payload. */
  user?: CollabUserOverride;
  /** Injectable WebSocket constructor for tests. */
  webSocketFactory?: (url: string) => CollabWebSocketLike;
  onStateChange?: (state: CollabConnectionState) => void;
  onPresenceChange?: (peers: CollabPresenceUser[]) => void;
  onCursorMove?: (event: CollabCursorEvent) => void;
  onGripDrag?: (event: CollabGripDragEvent) => void;
  onAnnotationEvent?: (event: CollabAnnotationEvent) => void;
  onRevisionUploaded?: (event: CollabRevisionUploadedEvent) => void;
  onResyncRequired?: (info: { docId: string; layoutName: string }) => void;
}

const COLLAB_MAX_GRIP_FRAME_BYTES = 48 * 1024;

/**
 * Resolves the `/ws/v1/collab` WebSocket URL strictly without query parameters or tokens.
 */
export function buildCollabWsUrl(baseUrl: string): string {
  const trimmed = baseUrl.trim().replace(/\/+$/, '');
  const fallbackOrigin =
    typeof window !== 'undefined' &&
    typeof window.location?.href === 'string' &&
    /^https?:\/\//i.test(window.location.href)
      ? window.location.href
      : 'http://127.0.0.1:8090/';

  if (!trimmed) {
    const u = new URL('/ws/v1/collab', fallbackOrigin);
    u.protocol = u.protocol === 'https:' ? 'wss:' : 'ws:';
    u.search = '';
    u.hash = '';
    return u.toString();
  }

  let parsed: URL;
  if (/^(wss?|https?):\/\//i.test(trimmed)) {
    parsed = new URL(trimmed);
  } else if (trimmed.startsWith('/') || trimmed.startsWith('./') || trimmed.startsWith('../')) {
    parsed = new URL(trimmed, fallbackOrigin);
  } else if (/^(\[[0-9a-fA-F:]+\]|[a-zA-Z0-9.-]+):\d+(\/.*)?$/.test(trimmed)) {
    parsed = new URL(`ws://${trimmed}`);
  } else {
    parsed = new URL(trimmed, fallbackOrigin);
  }

  if (parsed.protocol === 'https:') {
    parsed.protocol = 'wss:';
  } else if (parsed.protocol === 'http:') {
    parsed.protocol = 'ws:';
  }
  const basePath = parsed.pathname.replace(/\/+$/, '');
  parsed.pathname = `${basePath}/ws/v1/collab`;
  parsed.search = '';
  parsed.hash = '';
  return parsed.toString();
}

function clampGripPreviewParams(
  annotationId: string,
  params: readonly number[],
): number[] | null {
  const makeSerializedLen = (candidate: readonly number[]): number =>
    JSON.stringify({
      type: 'grip.drag',
      annotationId,
      geometry: { params: candidate },
      active: true,
    }).length;

  const direct = [...params];
  if (makeSerializedLen(direct) <= COLLAB_MAX_GRIP_FRAME_BYTES) {
    return direct;
  }

  // Stride-downsample long vertex streams (e.g. freehand/highlighter/polyline) while preserving
  // leading scalar header + first/last coordinate pairs so preview stays well under 64 KiB cap.
  const headerLen = direct.length % 2 === 1 ? 1 : 0;
  const pointCount = Math.floor((direct.length - headerLen) / 2);
  if (pointCount <= 4) {
    return null;
  }

  for (let stride = 2; stride <= pointCount; stride *= 2) {
    const downsampled: number[] = [];
    for (let h = 0; h < headerLen; h += 1) {
      downsampled.push(direct[h]!);
    }
    for (let i = 0; i < pointCount; i += stride) {
      const idx = headerLen + i * 2;
      downsampled.push(direct[idx]!, direct[idx + 1]!);
    }
    const lastIdx = headerLen + (pointCount - 1) * 2;
    if ((pointCount - 1) % stride !== 0) {
      downsampled.push(direct[lastIdx]!, direct[lastIdx + 1]!);
    }
    if (makeSerializedLen(downsampled) <= COLLAB_MAX_GRIP_FRAME_BYTES) {
      return downsampled;
    }
  }
  return null;
}

function parsePresenceUser(raw: unknown): CollabPresenceUser | null {
  if (!raw || typeof raw !== 'object') return null;
  const r = raw as Record<string, unknown>;
  const clientId = typeof r['clientId'] === 'string' ? r['clientId'] : '';
  if (!clientId) return null;
  return {
    clientId,
    sub: typeof r['sub'] === 'string' ? r['sub'] : '',
    displayName: typeof r['displayName'] === 'string' ? r['displayName'] : '审图员',
    role: (typeof r['role'] === 'string' ? r['role'] : 'reviewer') as ReviewerRole,
  };
}

/**
 * Framework-free `/ws/v1/collab` room client:
 * - Zero token in URL query string; authenticates via first-frame `{ type: 'hello', token?, docId, layoutName, user? }`
 * - 30 Hz throttled `cursor.move` & transient `grip.drag` ghost geometry (with immediate `active: false` flush)
 * - Exponential-backoff auto-reconnect (`400ms -> 800ms -> ... -> 10s`), stopping permanently on `4401`
 * - Incremental resync trigger on `resync_required`
 */
export class CollabRoomClient {
  private readonly baseUrl: string;
  private readonly wsFactory: (url: string) => CollabWebSocketLike;
  private readonly options: CollabRoomClientOptions;

  private authToken: string | undefined;
  private user: CollabUserOverride | undefined;
  private docId: string | null = null;
  private layoutName: string | null = null;
  private socket: CollabWebSocketLike | null = null;
  private state: CollabConnectionState = 'disconnected';
  private selfClientId: string | null = null;
  private readonly peers = new Map<string, CollabPresenceUser>();

  private reconnectAttempts = 0;
  private needsResyncOnSync = false;
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private manuallyDisconnected = false;
  private disposed = false;

  // 30 Hz outgoing cursor throttle
  private lastCursorSentAt = 0;
  private pendingCursor: { x: number; y: number; viewportId: number } | null = null;
  private cursorTimer: ReturnType<typeof setTimeout> | null = null;

  // 30 Hz outgoing grip.drag throttle
  private lastGripSentAt = 0;
  private pendingGrip: { annotationId: string; geometry: MarkupGeometry } | null = null;
  private gripTimer: ReturnType<typeof setTimeout> | null = null;

  constructor(options: CollabRoomClientOptions = {}) {
    this.options = options;
    this.baseUrl = options.baseUrl ?? '';
    this.authToken = options.authToken;
    this.user = options.user ? { ...options.user } : undefined;
    this.wsFactory =
      options.webSocketFactory ??
      ((url: string) => new WebSocket(url) as unknown as CollabWebSocketLike);
  }

  getState(): CollabConnectionState {
    return this.state;
  }

  getSelfClientId(): string | null {
    return this.selfClientId;
  }

  getPeers(): CollabPresenceUser[] {
    return Array.from(this.peers.values());
  }

  getRoom(): { docId: string; layoutName: string } | null {
    if (!this.docId || !this.layoutName) return null;
    return { docId: this.docId, layoutName: this.layoutName };
  }

  connect(docId: string, layoutName: string): void {
    if (this.disposed) return;
    const normDoc = docId.trim();
    const normLayout = layoutName.normalize('NFC').trim() || 'Model';
    if (!normDoc) return;
    if (
      this.docId === normDoc &&
      this.layoutName === normLayout &&
      this.socket &&
      (this.socket.readyState === 0 || this.socket.readyState === 1)
    ) {
      return;
    }
    this.docId = normDoc;
    this.layoutName = normLayout;
    this.manuallyDisconnected = false;
    this.reconnectAttempts = 0;
    this.openSocket();
  }

  switchRoom(docId: string, layoutName: string): void {
    this.connect(docId, layoutName);
  }

  updateIdentity(user: CollabUserOverride, authToken?: string): void {
    if (this.disposed) return;
    this.user = { ...user };
    if (authToken !== undefined) {
      this.authToken = authToken;
    }
    if (this.docId && this.layoutName && !this.manuallyDisconnected) {
      this.reconnectAttempts = 0;
      this.needsResyncOnSync = true;
      this.openSocket();
    }
  }

  disconnect(): void {
    this.manuallyDisconnected = true;
    this.needsResyncOnSync = false;
    this.clearTimers();
    this.teardownSocket(1000, 'client_disconnect');
    this.clearRoomState();
    this.setState('disconnected');
  }

  sendCursorMove(x: number, y: number, viewportId = 0): void {
    if (this.disposed || !Number.isFinite(x) || !Number.isFinite(y)) return;
    if (!this.socket || this.socket.readyState !== 1) return;

    const now = Date.now();
    const elapsed = now - this.lastCursorSentAt;
    if (elapsed >= COLLAB_THROTTLE_MS) {
      this.pendingCursor = null;
      if (this.cursorTimer) {
        clearTimeout(this.cursorTimer);
        this.cursorTimer = null;
      }
      this.lastCursorSentAt = now;
      this.sendJson({ type: 'cursor.move', x, y, viewportId });
    } else {
      this.pendingCursor = { x, y, viewportId };
      if (!this.cursorTimer) {
        this.cursorTimer = setTimeout(() => {
          this.cursorTimer = null;
          const queued = this.pendingCursor;
          this.pendingCursor = null;
          if (!queued || this.disposed || !this.socket || this.socket.readyState !== 1) return;
          this.lastCursorSentAt = Date.now();
          this.sendJson({
            type: 'cursor.move',
            x: queued.x,
            y: queued.y,
            viewportId: queued.viewportId,
          });
        }, COLLAB_THROTTLE_MS - elapsed);
      }
    }
  }

  sendGripDrag(annotationId: string, geometry: MarkupGeometry, active: boolean): void {
    if (this.disposed || !annotationId) return;
    if (!this.socket || this.socket.readyState !== 1) return;

    if (!active) {
      this.pendingGrip = null;
      if (this.gripTimer) {
        clearTimeout(this.gripTimer);
        this.gripTimer = null;
      }
      this.lastGripSentAt = Date.now();
      this.sendJson({
        type: 'grip.drag',
        annotationId,
        geometry: { params: [] },
        active: false,
      });
      return;
    }

    const now = Date.now();
    const elapsed = now - this.lastGripSentAt;
    if (elapsed >= COLLAB_THROTTLE_MS) {
      this.pendingGrip = null;
      if (this.gripTimer) {
        clearTimeout(this.gripTimer);
        this.gripTimer = null;
      }
      const safeParams = clampGripPreviewParams(annotationId, geometry.params);
      if (!safeParams) return;
      this.lastGripSentAt = now;
      this.sendJson({
        type: 'grip.drag',
        annotationId,
        geometry: { params: safeParams },
        active: true,
      });
    } else {
      this.pendingGrip = { annotationId, geometry: { params: [...geometry.params] } };
      if (!this.gripTimer) {
        this.gripTimer = setTimeout(() => {
          this.gripTimer = null;
          const queued = this.pendingGrip;
          this.pendingGrip = null;
          if (!queued || this.disposed || !this.socket || this.socket.readyState !== 1) return;
          const safeParams = clampGripPreviewParams(queued.annotationId, queued.geometry.params);
          if (!safeParams) return;
          this.lastGripSentAt = Date.now();
          this.sendJson({
            type: 'grip.drag',
            annotationId: queued.annotationId,
            geometry: { params: safeParams },
            active: true,
          });
        }, COLLAB_THROTTLE_MS - elapsed);
      }
    }
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.disconnect();
  }

  private setState(next: CollabConnectionState): void {
    if (this.state === next) return;
    this.state = next;
    this.options.onStateChange?.(next);
  }

  private clearRoomState(): void {
    this.selfClientId = null;
    if (this.peers.size > 0) {
      this.peers.clear();
      this.options.onPresenceChange?.([]);
    }
  }

  private clearTimers(): void {
    if (this.reconnectTimer) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    if (this.cursorTimer) {
      clearTimeout(this.cursorTimer);
      this.cursorTimer = null;
    }
    if (this.gripTimer) {
      clearTimeout(this.gripTimer);
      this.gripTimer = null;
    }
    this.pendingCursor = null;
    this.pendingGrip = null;
  }

  private teardownSocket(code?: number, reason?: string): void {
    const ws = this.socket;
    this.socket = null;
    if (!ws) return;
    ws.onopen = null;
    ws.onmessage = null;
    ws.onclose = null;
    ws.onerror = null;
    try {
      if (ws.readyState === 0 || ws.readyState === 1) {
        ws.close(code, reason);
      }
    } catch {
      // Ignore already-closed sockets.
    }
  }

  private openSocket(): void {
    if (this.disposed || !this.docId || !this.layoutName) return;
    this.clearTimers();
    this.teardownSocket(1000, 'room_switch');
    this.clearRoomState();
    this.setState(this.reconnectAttempts > 0 ? 'reconnecting' : 'connecting');

    const url = buildCollabWsUrl(this.baseUrl);
    let ws: CollabWebSocketLike;
    try {
      ws = this.wsFactory(url);
    } catch {
      this.scheduleReconnect();
      return;
    }
    this.socket = ws;

    ws.onopen = () => {
      if (this.disposed || this.socket !== ws || !this.docId || !this.layoutName) return;
      const hello: Record<string, unknown> = {
        type: 'hello',
        docId: this.docId,
        layoutName: this.layoutName,
      };
      if (this.authToken) {
        hello['token'] = this.authToken;
      }
      if (this.user) {
        const userPayload: Record<string, string> = {};
        if (this.user.sub) userPayload['sub'] = this.user.sub;
        if (this.user.displayName) userPayload['displayName'] = this.user.displayName;
        if (this.user.role) userPayload['role'] = this.user.role;
        if (Object.keys(userPayload).length > 0) {
          hello['user'] = userPayload;
        }
      }
      this.sendJson(hello);
    };

    ws.onmessage = (ev) => {
      if (this.disposed || this.socket !== ws) return;
      if (typeof ev.data !== 'string') return;
      let parsed: Record<string, unknown>;
      try {
        parsed = JSON.parse(ev.data) as Record<string, unknown>;
      } catch {
        return;
      }
      this.handleServerMessage(parsed);
    };

    ws.onerror = () => {
      // Let onclose drive reconnection uniformly.
    };

    ws.onclose = (ev) => {
      if (this.socket !== ws) return;
      this.socket = null;
      this.clearRoomState();
      if (this.disposed || this.manuallyDisconnected) {
        this.setState('disconnected');
        return;
      }
      if (ev?.code === COLLAB_WS_CLOSE_UNAUTHORIZED) {
        this.setState('unauthorized');
        return;
      }
      this.scheduleReconnect();
    };
  }

  private scheduleReconnect(): void {
    if (this.disposed || this.manuallyDisconnected || !this.docId || !this.layoutName) return;
    const delayMs = Math.min(
      RECONNECT_MAX_MS,
      RECONNECT_INITIAL_MS * Math.pow(2, this.reconnectAttempts),
    );
    this.reconnectAttempts += 1;
    this.needsResyncOnSync = true;
    this.setState('reconnecting');
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null;
      if (this.disposed || this.manuallyDisconnected) return;
      this.openSocket();
    }, delayMs);
  }

  private sendJson(payload: Record<string, unknown>): void {
    if (!this.socket || this.socket.readyState !== 1) return;
    try {
      this.socket.send(JSON.stringify(payload));
    } catch {
      // Socket error/close will trigger reconnect.
    }
  }

  private handleServerMessage(msg: Record<string, unknown>): void {
    const type = typeof msg['type'] === 'string' ? msg['type'] : '';
    switch (type) {
      case 'presence.sync': {
        const shouldResync = this.reconnectAttempts > 0 || this.needsResyncOnSync;
        this.reconnectAttempts = 0;
        this.needsResyncOnSync = false;
        this.selfClientId = typeof msg['clientId'] === 'string' ? msg['clientId'] : null;
        this.peers.clear();
        if (Array.isArray(msg['users'])) {
          for (const rawUser of msg['users']) {
            const u = parsePresenceUser(rawUser);
            if (u && u.clientId !== this.selfClientId) {
              this.peers.set(u.clientId, u);
            }
          }
        }
        this.setState('connected');
        this.options.onPresenceChange?.(this.getPeers());
        if (shouldResync && this.docId && this.layoutName) {
          this.options.onResyncRequired?.({
            docId: typeof msg['docId'] === 'string' ? msg['docId'] : this.docId,
            layoutName: typeof msg['layoutName'] === 'string' ? msg['layoutName'] : this.layoutName,
          });
        }
        break;
      }
      case 'presence.join': {
        const u = parsePresenceUser(msg['user']);
        if (u && u.clientId !== this.selfClientId) {
          this.peers.set(u.clientId, u);
          this.options.onPresenceChange?.(this.getPeers());
        }
        break;
      }
      case 'presence.leave': {
        const cid = typeof msg['clientId'] === 'string' ? msg['clientId'] : '';
        if (cid && this.peers.delete(cid)) {
          this.options.onPresenceChange?.(this.getPeers());
        }
        break;
      }
      case 'cursor.move': {
        const cid = typeof msg['clientId'] === 'string' ? msg['clientId'] : '';
        const x = Number(msg['x']);
        const y = Number(msg['y']);
        if (!cid || cid === this.selfClientId || !Number.isFinite(x) || !Number.isFinite(y)) {
          break;
        }
        const user =
          parsePresenceUser(msg['user']) ??
          this.peers.get(cid) ?? {
            clientId: cid,
            sub: '',
            displayName: '审图员',
            role: 'reviewer',
          };
        this.options.onCursorMove?.({
          clientId: cid,
          user,
          x,
          y,
          viewportId: Number(msg['viewportId'] ?? 0),
        });
        break;
      }
      case 'grip.drag': {
        const cid = typeof msg['clientId'] === 'string' ? msg['clientId'] : '';
        const annotationId = typeof msg['annotationId'] === 'string' ? msg['annotationId'] : '';
        if (!cid || cid === this.selfClientId || !annotationId) break;
        const user =
          parsePresenceUser(msg['user']) ??
          this.peers.get(cid) ?? {
            clientId: cid,
            sub: '',
            displayName: '审图员',
            role: 'reviewer',
          };
        const geomObj =
          msg['geometry'] && typeof msg['geometry'] === 'object'
            ? (msg['geometry'] as { params?: unknown })
            : null;
        const params = Array.isArray(geomObj?.params) ? geomObj.params.map(Number) : [];
        const active = msg['active'] !== false;
        this.options.onGripDrag?.({
          clientId: cid,
          user,
          annotationId,
          geometry: { params },
          active,
        });
        break;
      }
      case 'annotation.created': {
        if (msg['annotation']) {
          this.options.onAnnotationEvent?.({
            type: 'annotation.created',
            annotation: deserializeAnnotationDto(msg['annotation']),
          });
        }
        break;
      }
      case 'annotation.updated': {
        if (msg['annotation']) {
          this.options.onAnnotationEvent?.({
            type: 'annotation.updated',
            annotation: deserializeAnnotationDto(msg['annotation']),
          });
        }
        break;
      }
      case 'annotation.deleted': {
        const annotationId = typeof msg['annotationId'] === 'string' ? msg['annotationId'] : '';
        const layoutName = typeof msg['layoutName'] === 'string' ? msg['layoutName'] : '';
        if (annotationId) {
          this.options.onAnnotationEvent?.({
            type: 'annotation.deleted',
            annotationId,
            layoutName,
          });
        }
        break;
      }
      case 'annotation.cleared': {
        this.options.onAnnotationEvent?.({
          type: 'annotation.cleared',
          docId: typeof msg['docId'] === 'string' ? msg['docId'] : (this.docId ?? ''),
          layoutName:
            typeof msg['layoutName'] === 'string' ? msg['layoutName'] : (this.layoutName ?? ''),
          deletedCount: Number(msg['deletedCount'] ?? 0),
        });
        break;
      }
      case 'annotation.replied': {
        if (msg['annotation'] && msg['reply']) {
          const annotation = deserializeAnnotationDto(msg['annotation']);
          const reply = deserializeAnnotationReplyDto(msg['reply'], annotation.annotationId);
          this.options.onAnnotationEvent?.({
            type: 'annotation.replied',
            annotation,
            reply,
          });
        }
        break;
      }
      case 'revision.uploaded': {
        const docId = typeof msg['docId'] === 'string' ? msg['docId'] : (this.docId ?? '');
        const revId = typeof msg['revId'] === 'string' ? msg['revId'] : '';
        const revNo = Number(msg['revNo'] ?? 0);
        if (docId && revId) {
          this.options.onRevisionUploaded?.({ docId, revId, revNo });
        }
        break;
      }
      case 'resync_required': {
        this.options.onResyncRequired?.({
          docId: typeof msg['docId'] === 'string' ? msg['docId'] : (this.docId ?? ''),
          layoutName:
            typeof msg['layoutName'] === 'string' ? msg['layoutName'] : (this.layoutName ?? ''),
        });
        break;
      }
      default:
        break;
    }
  }
}
