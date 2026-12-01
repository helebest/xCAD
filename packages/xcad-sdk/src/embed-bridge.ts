import type { CaptureViewportOptions } from './capture.js';
import type { BackgroundTheme, WorldCoords } from './types.js';
import type { WatermarkConfig } from './watermark.js';

export type EmbedAuthMode = 'open' | 'bearer';

export interface EmbedInitPayload {
  bearerToken?: string | undefined;
  docId?: string | undefined;
  revId?: string | undefined;
  layoutName?: string | undefined;
  theme?: BackgroundTheme | undefined;
  watermark?: Partial<WatermarkConfig> | undefined;
}

export interface EmbedCaptureResponseData {
  width: number;
  height: number;
  dataUrl: string;
  watermarkApplied: boolean;
}

export interface EmbedBridgeHandlers {
  onInit?: (payload: EmbedInitPayload) => unknown;
  onOpenDrawing?: (payload: {
    docId: string;
    revId?: string | undefined;
    layoutName?: string | undefined;
  }) => unknown;
  onSwitchLayout?: (payload: {
    layoutId?: string | undefined;
    layoutName?: string | undefined;
  }) => unknown;
  onSetLayerVisible?: (payload: {
    layerId: number;
    visible: boolean;
  }) => unknown;
  onFlyToBbox?: (payload: {
    bboxWcs: [number, number, number, number];
    padding?: number | undefined;
  }) => unknown;
  onFocusAnnotation?: (payload: { annotationId: string }) => unknown;
  onWcsToScreen?: (payload: WorldCoords) => WorldCoords | null | Promise<WorldCoords | null>;
  onScreenToWcs?: (payload: WorldCoords) => WorldCoords | null | Promise<WorldCoords | null>;
  onSetWatermark?: (payload: {
    config: Partial<WatermarkConfig>;
  }) => unknown;
  onCaptureViewport?: (
    payload: { options?: CaptureViewportOptions | undefined },
  ) => EmbedCaptureResponseData | Promise<EmbedCaptureResponseData>;
  onGetState?: () => Record<string, unknown> | Promise<Record<string, unknown>>;
}

export interface EmbedOriginPolicy {
  /** Server-configured allowed parent origins (`GET /api/v1/session -> embedAllowedOrigins`). */
  allowedOrigins: readonly string[];
  /** Active server authentication mode (`'open' | 'bearer'`). */
  authMode: EmbedAuthMode;
  /**
   * Optional explicit `?parentOrigin=` query parameter accepted ONLY when `allowedOrigins` is
   * empty AND `authMode === 'open'` (local development convenience).
   */
  devParentOrigin?: string | null | undefined;
}

export interface XCadEmbedBridgeOptions extends EmbedOriginPolicy {
  hostWindow?: Window;
  handlers: EmbedBridgeHandlers;
}

export interface EmbedInboundMessage {
  type: string;
  requestId?: string;
  payload?: unknown;
}

/**
 * Normalizes an HTTP/HTTPS origin string (stripping path/trailing slash) and strictly rejects
 * wildcards (`*`), opaque `'null'`, and non-HTTP(S) schemes.
 */
export function normalizeEmbedOrigin(raw: string | null | undefined): string | null {
  if (typeof raw !== 'string') return null;
  const trimmed = raw.trim();
  if (!trimmed || trimmed === '*' || trimmed.toLowerCase() === 'null') {
    return null;
  }
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
      return null;
    }
    return parsed.origin;
  } catch {
    return null;
  }
}

/**
 * Resolves the effective list of permitted parent origins from server policy.
 */
export function resolvePermittedParentOrigins(policy: EmbedOriginPolicy): string[] {
  const normalized: string[] = [];
  for (const raw of policy.allowedOrigins) {
    const clean = normalizeEmbedOrigin(raw);
    if (clean && !normalized.includes(clean)) {
      normalized.push(clean);
    }
  }
  if (normalized.length > 0) {
    return normalized;
  }
  if (policy.authMode === 'open') {
    const dev = normalizeEmbedOrigin(policy.devParentOrigin);
    if (dev) {
      return [dev];
    }
  }
  return [];
}

/**
 * Verifies whether `origin` is permitted to communicate with the embedded xCAD viewer.
 */
export function isAllowedEmbedOrigin(origin: string, policy: EmbedOriginPolicy): boolean {
  const cleanOrigin = normalizeEmbedOrigin(origin);
  if (!cleanOrigin) return false;
  const permitted = resolvePermittedParentOrigins(policy);
  return permitted.includes(cleanOrigin);
}

/**
 * Secure `iframe postMessage` integration bridge (`S-02`):
 * - Verifies `ev.source === window.parent` and `ev.origin` against `embedAllowedOrigins`.
 * - Receives Bearer tokens strictly in memory via `{ type: 'xcad:init', payload: { bearerToken } }`
 *   (never reads secrets from URL query parameters).
 * - Always specifies an exact `targetOrigin` on outbound `postMessage` calls (never `'*'`).
 */
export class XCadEmbedBridge {
  private readonly hostWindow: Window | null;
  private readonly handlers: EmbedBridgeHandlers;
  private policy: EmbedOriginPolicy;
  private lockedParentOrigin: string | null = null;
  private started = false;
  private disposed = false;
  private readonly boundMessageHandler: (ev: MessageEvent) => void;

  constructor(options: XCadEmbedBridgeOptions) {
    this.hostWindow = options.hostWindow ?? (typeof window !== 'undefined' ? window : null);
    this.handlers = options.handlers;
    this.policy = {
      allowedOrigins: [...options.allowedOrigins],
      authMode: options.authMode,
      devParentOrigin: options.devParentOrigin ?? null,
    };
    this.boundMessageHandler = (ev: MessageEvent) => {
      void this.handleMessage(ev);
    };
  }

  updatePolicy(policy: Partial<EmbedOriginPolicy>): void {
    this.policy = {
      allowedOrigins: policy.allowedOrigins
        ? [...policy.allowedOrigins]
        : this.policy.allowedOrigins,
      authMode: policy.authMode ?? this.policy.authMode,
      devParentOrigin:
        policy.devParentOrigin !== undefined
          ? policy.devParentOrigin
          : this.policy.devParentOrigin,
    };
    if (this.lockedParentOrigin && !isAllowedEmbedOrigin(this.lockedParentOrigin, this.policy)) {
      this.lockedParentOrigin = null;
    }
  }

  getLockedParentOrigin(): string | null {
    return this.lockedParentOrigin;
  }

  isEmbedded(): boolean {
    if (!this.hostWindow) return false;
    try {
      return Boolean(this.hostWindow.parent && this.hostWindow.parent !== this.hostWindow);
    } catch {
      return false;
    }
  }

  start(): void {
    if (this.disposed || this.started || !this.hostWindow) return;
    this.started = true;
    this.hostWindow.addEventListener('message', this.boundMessageHandler);

    // Announce readiness strictly to explicit whitelisted origins — NEVER `'*'`.
    if (this.isEmbedded()) {
      const permitted = resolvePermittedParentOrigins(this.policy);
      for (const origin of permitted) {
        this.postExact(origin, {
          type: 'xcad:ready',
          payload: { protocolVersion: 1 },
        });
      }
    }
  }

  emitEvent(type: string, payload: unknown): boolean {
    if (this.disposed || !this.lockedParentOrigin) {
      return false;
    }
    return this.postExact(this.lockedParentOrigin, { type, payload });
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    if (this.started && this.hostWindow) {
      this.hostWindow.removeEventListener('message', this.boundMessageHandler);
    }
    this.started = false;
    this.lockedParentOrigin = null;
  }

  private postExact(targetOrigin: string, message: unknown): boolean {
    if (!this.hostWindow || !this.hostWindow.parent || this.hostWindow.parent === this.hostWindow) {
      return false;
    }
    const cleanTarget = normalizeEmbedOrigin(targetOrigin);
    if (!cleanTarget) {
      return false;
    }
    try {
      this.hostWindow.parent.postMessage(message, cleanTarget);
      return true;
    } catch {
      return false;
    }
  }

  private async handleMessage(ev: MessageEvent): Promise<void> {
    if (this.disposed || !this.hostWindow) return;
    // 1. Strict source identity check: message MUST originate from `window.parent`.
    if (!this.hostWindow.parent || ev.source !== this.hostWindow.parent) {
      return;
    }
    // 2. Strict origin allowlist check.
    if (!isAllowedEmbedOrigin(ev.origin, this.policy)) {
      return;
    }
    const verifiedOrigin = normalizeEmbedOrigin(ev.origin);
    if (!verifiedOrigin) return;
    if (this.lockedParentOrigin && verifiedOrigin !== this.lockedParentOrigin) {
      return;
    }

    const raw = ev.data as EmbedInboundMessage | null | undefined;
    if (!raw || typeof raw !== 'object' || typeof raw.type !== 'string') {
      return;
    }
    if (!raw.type.startsWith('xcad:')) {
      return;
    }

    this.lockedParentOrigin = verifiedOrigin;
    const requestId = typeof raw.requestId === 'string' ? raw.requestId : undefined;

    const reply = (ok: boolean, data?: unknown, error?: string) => {
      if (!requestId) return;
      this.postExact(verifiedOrigin, {
        type: 'xcad:response',
        requestId,
        ok,
        ...(ok ? { data } : { error }),
      });
    };

    try {
      const payload = (raw.payload ?? {}) as Record<string, unknown>;
      switch (raw.type) {
        case 'xcad:init': {
          const initPayload: EmbedInitPayload = {
            bearerToken:
              typeof payload['bearerToken'] === 'string' ? payload['bearerToken'] : undefined,
            docId: typeof payload['docId'] === 'string' ? payload['docId'] : undefined,
            revId: typeof payload['revId'] === 'string' ? payload['revId'] : undefined,
            layoutName:
              typeof payload['layoutName'] === 'string' ? payload['layoutName'] : undefined,
            theme:
              payload['theme'] === 'dark' ||
              payload['theme'] === 'light' ||
              payload['theme'] === 'gray'
                ? payload['theme']
                : undefined,
            watermark:
              payload['watermark'] && typeof payload['watermark'] === 'object'
                ? (payload['watermark'] as Partial<WatermarkConfig>)
                : undefined,
          };
          const out = await this.handlers.onInit?.(initPayload);
          reply(true, out ?? { initialized: true });
          break;
        }
        case 'xcad:openDrawing': {
          if (typeof payload['docId'] !== 'string' || !payload['docId'].trim()) {
            reply(false, undefined, 'docId is required');
            return;
          }
          const out = await this.handlers.onOpenDrawing?.({
            docId: payload['docId'],
            revId: typeof payload['revId'] === 'string' ? payload['revId'] : undefined,
            layoutName:
              typeof payload['layoutName'] === 'string' ? payload['layoutName'] : undefined,
          });
          reply(true, out ?? { opened: true });
          break;
        }
        case 'xcad:switchLayout': {
          const out = await this.handlers.onSwitchLayout?.({
            layoutId: typeof payload['layoutId'] === 'string' ? payload['layoutId'] : undefined,
            layoutName:
              typeof payload['layoutName'] === 'string' ? payload['layoutName'] : undefined,
          });
          reply(true, out ?? { switched: true });
          break;
        }
        case 'xcad:setLayerVisible': {
          if (typeof payload['layerId'] !== 'number' || typeof payload['visible'] !== 'boolean') {
            reply(false, undefined, 'layerId (number) and visible (boolean) are required');
            return;
          }
          const out = await this.handlers.onSetLayerVisible?.({
            layerId: payload['layerId'],
            visible: payload['visible'],
          });
          reply(true, out ?? { updated: true });
          break;
        }
        case 'xcad:flyToBbox': {
          const bbox = payload['bboxWcs'];
          if (
            !Array.isArray(bbox) ||
            bbox.length !== 4 ||
            !bbox.every((n) => typeof n === 'number' && Number.isFinite(n))
          ) {
            reply(false, undefined, 'bboxWcs must be a 4-number array');
            return;
          }
          const out = await this.handlers.onFlyToBbox?.({
            bboxWcs: bbox as [number, number, number, number],
            padding: typeof payload['padding'] === 'number' ? payload['padding'] : undefined,
          });
          reply(true, out ?? { flown: true });
          break;
        }
        case 'xcad:focusAnnotation': {
          if (typeof payload['annotationId'] !== 'string' || !payload['annotationId'].trim()) {
            reply(false, undefined, 'annotationId is required');
            return;
          }
          const out = await this.handlers.onFocusAnnotation?.({
            annotationId: payload['annotationId'],
          });
          reply(true, out ?? { focused: true });
          break;
        }
        case 'xcad:wcsToScreen': {
          if (typeof payload['x'] !== 'number' || typeof payload['y'] !== 'number') {
            reply(false, undefined, 'x and y numbers are required');
            return;
          }
          const out = await this.handlers.onWcsToScreen?.({ x: payload['x'], y: payload['y'] });
          reply(true, out ?? null);
          break;
        }
        case 'xcad:screenToWcs': {
          if (typeof payload['x'] !== 'number' || typeof payload['y'] !== 'number') {
            reply(false, undefined, 'x and y numbers are required');
            return;
          }
          const out = await this.handlers.onScreenToWcs?.({ x: payload['x'], y: payload['y'] });
          reply(true, out ?? null);
          break;
        }
        case 'xcad:setWatermark': {
          const cfg =
            payload['config'] && typeof payload['config'] === 'object'
              ? (payload['config'] as Partial<WatermarkConfig>)
              : (payload as Partial<WatermarkConfig>);
          const out = await this.handlers.onSetWatermark?.({ config: cfg });
          reply(true, out ?? { updated: true });
          break;
        }
        case 'xcad:captureViewport': {
          if (!this.handlers.onCaptureViewport) {
            reply(false, undefined, 'captureViewport handler is not registered');
            return;
          }
          const opts =
            payload['options'] && typeof payload['options'] === 'object'
              ? (payload['options'] as CaptureViewportOptions)
              : (payload as CaptureViewportOptions);
          const out = await this.handlers.onCaptureViewport({ options: opts });
          reply(true, out);
          break;
        }
        case 'xcad:getState': {
          const out = await this.handlers.onGetState?.();
          reply(true, out ?? {});
          break;
        }
        default: {
          reply(false, undefined, `Unsupported embed command: ${raw.type}`);
        }
      }
    } catch (err) {
      reply(false, undefined, err instanceof Error ? err.message : String(err));
    }
  }
}
