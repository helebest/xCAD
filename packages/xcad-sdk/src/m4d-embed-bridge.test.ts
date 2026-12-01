import { describe, expect, it, vi } from 'vitest';
import {
  XCadEmbedBridge,
  isAllowedEmbedOrigin,
  normalizeEmbedOrigin,
  type EmbedBridgeHandlers,
} from './embed-bridge.js';

function createMockHostEnvironment() {
  const listeners = new Set<(ev: MessageEvent) => void>();
  const postedToParent: Array<{ message: unknown; targetOrigin: string }> = [];

  const parentWindow = {
    postMessage: vi.fn((message: unknown, targetOrigin: string) => {
      postedToParent.push({ message, targetOrigin });
    }),
  } as unknown as Window;

  const hostWindow = {
    parent: parentWindow,
    addEventListener: vi.fn((type: string, fn: (ev: MessageEvent) => void) => {
      if (type === 'message') listeners.add(fn);
    }),
    removeEventListener: vi.fn((type: string, fn: (ev: MessageEvent) => void) => {
      if (type === 'message') listeners.delete(fn);
    }),
  } as unknown as Window;

  const dispatch = (origin: string, source: unknown, data: unknown) => {
    const ev = { origin, source, data } as unknown as MessageEvent;
    for (const fn of listeners) {
      fn(ev);
    }
  };

  return { hostWindow, parentWindow, postedToParent, dispatch };
}

describe('S-02 XCadEmbedBridge origin security & postMessage RPC (embed-bridge.ts)', () => {
  it('normalizes valid http/https origins and rejects wildcards, null, and non-http schemes', () => {
    expect(normalizeEmbedOrigin('https://host.example.com/')).toBe('https://host.example.com');
    expect(normalizeEmbedOrigin('http://localhost:8080/path')).toBe('http://localhost:8080');
    expect(normalizeEmbedOrigin('*')).toBeNull();
    expect(normalizeEmbedOrigin('null')).toBeNull();
    expect(normalizeEmbedOrigin('javascript:alert(1)')).toBeNull();

    expect(
      isAllowedEmbedOrigin('https://host.example.com', {
        allowedOrigins: ['https://host.example.com'],
        authMode: 'bearer',
      }),
    ).toBe(true);
    expect(
      isAllowedEmbedOrigin('https://evil.example.com', {
        allowedOrigins: ['https://host.example.com'],
        authMode: 'bearer',
      }),
    ).toBe(false);
    // In bearer mode with empty allowlist, even devParentOrigin MUST be rejected.
    expect(
      isAllowedEmbedOrigin('http://localhost:8080', {
        allowedOrigins: [],
        authMode: 'bearer',
        devParentOrigin: 'http://localhost:8080',
      }),
    ).toBe(false);
    // In open mode with empty allowlist, explicit devParentOrigin is permitted.
    expect(
      isAllowedEmbedOrigin('http://localhost:8080', {
        allowedOrigins: [],
        authMode: 'open',
        devParentOrigin: 'http://localhost:8080',
      }),
    ).toBe(true);
  });

  it('rejects forged origin or wrong ev.source and never uses wildcard targetOrigin', async () => {
    const env = createMockHostEnvironment();
    const onInit = vi.fn();
    const handlers: EmbedBridgeHandlers = {
      onInit,
      onWcsToScreen: vi.fn((pt) => ({ x: pt.x * 2, y: pt.y * 2 })),
      onScreenToWcs: vi.fn((pt) => ({ x: pt.x / 2, y: pt.y / 2 })),
    };

    const bridge = new XCadEmbedBridge({
      hostWindow: env.hostWindow,
      allowedOrigins: ['https://host.example.com'],
      authMode: 'bearer',
      handlers,
    });
    bridge.start();

    // Ready announcement goes strictly to explicit whitelisted origin, NEVER '*'.
    expect(env.postedToParent.length).toBe(1);
    expect(env.postedToParent[0]!.targetOrigin).toBe('https://host.example.com');
    expect(env.postedToParent.some((m) => m.targetOrigin === '*')).toBe(false);

    // 1. Evil origin with matching parent source -> ignored.
    env.dispatch('https://attacker.example', env.parentWindow, {
      type: 'xcad:init',
      requestId: 'r1',
      payload: { bearerToken: 'stolen' },
    });
    expect(onInit).not.toHaveBeenCalled();

    // 2. Right origin but wrong ev.source (e.g., sibling iframe) -> ignored.
    env.dispatch('https://host.example.com', {} as Window, {
      type: 'xcad:init',
      requestId: 'r2',
      payload: { bearerToken: 'wrong-source' },
    });
    expect(onInit).not.toHaveBeenCalled();

    // 3. Valid parent source + whitelisted origin -> accepted, token handed off in memory, response sent to exact origin!
    env.dispatch('https://host.example.com', env.parentWindow, {
      type: 'xcad:init',
      requestId: 'r3',
      payload: { bearerToken: 'v2.secret-mem-token', docId: 'doc-42' },
    });
    await new Promise((r) => setTimeout(r, 0));

    expect(onInit).toHaveBeenCalledWith({
      bearerToken: 'v2.secret-mem-token',
      docId: 'doc-42',
    });
    expect(bridge.getLockedParentOrigin()).toBe('https://host.example.com');

    // Coordinate conversion RPC round-trip
    env.dispatch('https://host.example.com', env.parentWindow, {
      type: 'xcad:wcsToScreen',
      requestId: 'r4',
      payload: { x: 15, y: 25 },
    });
    await new Promise((r) => setTimeout(r, 0));

    const coordReply = env.postedToParent.find(
      (m) => (m.message as { requestId?: string }).requestId === 'r4',
    );
    expect(coordReply).toBeDefined();
    expect(coordReply!.targetOrigin).toBe('https://host.example.com');
    expect(coordReply!.message).toMatchObject({
      type: 'xcad:response',
      requestId: 'r4',
      ok: true,
      data: { x: 30, y: 50 },
    });

    // Outbound events strictly target lockedParentOrigin and never '*'.
    bridge.emitEvent('xcad:sceneLoaded', { docId: 'doc-42' });
    const last = env.postedToParent[env.postedToParent.length - 1]!;
    expect(last.targetOrigin).toBe('https://host.example.com');
    expect(env.postedToParent.every((m) => m.targetOrigin !== '*')).toBe(true);

    // 4. Once lockedParentOrigin is bound, a message from ANOTHER allowlisted origin MUST be rejected.
    bridge.updatePolicy({
      allowedOrigins: ['https://host.example.com', 'https://other-allowed.example.com'],
      authMode: 'bearer',
    });
    const beforeCount = env.postedToParent.length;
    env.dispatch('https://other-allowed.example.com', env.parentWindow, {
      type: 'xcad:wcsToScreen',
      requestId: 'r5-hijack',
      payload: { x: 1, y: 2 },
    });
    await new Promise((r) => setTimeout(r, 0));
    expect(env.postedToParent.length).toBe(beforeCount);

    bridge.dispose();
  });
});
