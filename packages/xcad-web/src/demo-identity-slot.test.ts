import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  DEMO_LEASES_LOCAL_KEY,
  DEMO_LEASE_HEARTBEAT_MS,
  DEMO_LEASE_TTL_MS,
  DEMO_SLOT_SESSION_KEY,
  acquireDemoIdentitySlot,
} from './lib/demo-identity-slot';

class MemoryStorage implements Storage {
  private readonly store = new Map<string, string>();
  get length(): number {
    return this.store.size;
  }
  clear(): void {
    this.store.clear();
  }
  getItem(key: string): string | null {
    return this.store.get(key) ?? null;
  }
  key(index: number): string | null {
    return Array.from(this.store.keys())[index] ?? null;
  }
  removeItem(key: string): void {
    this.store.delete(key);
  }
  setItem(key: string, value: string): void {
    this.store.set(key, String(value));
  }
}

describe('demo-identity-slot (PR 2 multi-tab 1..9 allocator)', () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it('claims smallest free slots 1, 2, 3 across concurrent tabs and reclaims released slots', () => {
    let nowMs = 1_700_000_000_000;
    const sharedLocal = new MemoryStorage();
    const tab1Session = new MemoryStorage();
    const tab2Session = new MemoryStorage();
    const tab3Session = new MemoryStorage();

    const h1 = acquireDemoIdentitySlot({
      now: () => nowMs,
      tabId: 'tab-1',
      sessionStorage: tab1Session,
      localStorage: sharedLocal,
      registerPagehide: false,
    });
    expect(h1.identity).toEqual({
      slot: 1,
      sub: 'demo-user-1',
      displayName: '演示用户 1',
      avatarText: '1',
    });

    const h2 = acquireDemoIdentitySlot({
      now: () => nowMs,
      tabId: 'tab-2',
      sessionStorage: tab2Session,
      localStorage: sharedLocal,
      registerPagehide: false,
    });
    expect(h2.identity).toEqual({
      slot: 2,
      sub: 'demo-user-2',
      displayName: '演示用户 2',
      avatarText: '2',
    });

    const h3 = acquireDemoIdentitySlot({
      now: () => nowMs,
      tabId: 'tab-3',
      sessionStorage: tab3Session,
      localStorage: sharedLocal,
      registerPagehide: false,
    });
    expect(h3.identity.slot).toBe(3);

    // Release tab 2 -> next fresh tab reclaims slot 2 (smallest free)
    h2.release();
    const tab4Session = new MemoryStorage();
    const h4 = acquireDemoIdentitySlot({
      now: () => nowMs,
      tabId: 'tab-4',
      sessionStorage: tab4Session,
      localStorage: sharedLocal,
      registerPagehide: false,
    });
    expect(h4.identity).toEqual({
      slot: 2,
      sub: 'demo-user-2',
      displayName: '演示用户 2',
      avatarText: '2',
    });

    h1.release();
    h3.release();
    h4.release();
  });

  it('preserves exact slot across F5 reload via sessionStorage and renews/expires leases via heartbeat TTL', () => {
    let nowMs = 1_700_000_000_000;
    const sharedLocal = new MemoryStorage();
    const tab1Session = new MemoryStorage();
    const tab2Session = new MemoryStorage();

    const h1 = acquireDemoIdentitySlot({
      now: () => nowMs,
      tabId: 'tab-1',
      sessionStorage: tab1Session,
      localStorage: sharedLocal,
      registerPagehide: false,
    });
    const h2 = acquireDemoIdentitySlot({
      now: () => nowMs,
      tabId: 'tab-2',
      sessionStorage: tab2Session,
      localStorage: sharedLocal,
      registerPagehide: false,
    });
    expect(h2.identity.slot).toBe(2);
    expect(tab2Session.getItem(DEMO_SLOT_SESSION_KEY)).toBe('2');

    // Simulate F5 reload of tab 2: pagehide releases old lease, new boot reuses sessionStorage slot 2
    h2.release();
    const h2Reloaded = acquireDemoIdentitySlot({
      now: () => nowMs + 1000,
      tabId: 'tab-2-reloaded',
      sessionStorage: tab2Session,
      localStorage: sharedLocal,
      registerPagehide: false,
    });
    expect(h2Reloaded.identity.slot).toBe(2);

    // Advance time by heartbeat -> h1 & h2Reloaded renew leases; if h1 stops renewing and TTL elapses, slot 1 is reclaimed
    nowMs += DEMO_LEASE_HEARTBEAT_MS;
    vi.advanceTimersByTime(DEMO_LEASE_HEARTBEAT_MS);
    h1.release();

    // Manually plant a stale expired lease for slot 1 and verify new tab reclaims slot 1
    const raw = JSON.parse(sharedLocal.getItem(DEMO_LEASES_LOCAL_KEY) ?? '{}') as Record<
      string,
      { slot: number; expiresAt: number }
    >;
    raw['stale-crashed-tab'] = { slot: 1, expiresAt: nowMs - 1 };
    sharedLocal.setItem(DEMO_LEASES_LOCAL_KEY, JSON.stringify(raw));

    const tabFreshSession = new MemoryStorage();
    const hFresh = acquireDemoIdentitySlot({
      now: () => nowMs + DEMO_LEASE_TTL_MS - 1000,
      tabId: 'tab-fresh',
      sessionStorage: tabFreshSession,
      localStorage: sharedLocal,
      registerPagehide: false,
    });
    expect(hFresh.identity.slot).toBe(1);

    h2Reloaded.release();
    hFresh.release();
  });

  it('scales smoothly beyond 9 concurrent tabs (10, 11) and degrades silently when storage throws', () => {
    const nowMs = 1_700_000_000_000;
    const sharedLocal = new MemoryStorage();
    const handles = Array.from({ length: 10 }, (_, idx) =>
      acquireDemoIdentitySlot({
        now: () => nowMs,
        tabId: `tab-${idx + 1}`,
        sessionStorage: new MemoryStorage(),
        localStorage: sharedLocal,
        registerPagehide: false,
      }),
    );
    expect(handles.map((h) => h.identity.slot)).toEqual([1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
    expect(handles[9]!.identity).toEqual({
      slot: 10,
      sub: 'demo-user-10',
      displayName: '演示用户 10',
      avatarText: '10',
    });
    for (const h of handles) h.release();

    // Storage throwing (e.g. sandboxed iframe / private browsing quota error) never throws
    const brokenStorage = {
      get length() {
        return 0;
      },
      clear: () => {
        throw new Error('SecurityError');
      },
      getItem: () => {
        throw new Error('SecurityError');
      },
      key: () => null,
      removeItem: () => {
        throw new Error('SecurityError');
      },
      setItem: () => {
        throw new Error('QuotaExceededError');
      },
    } as Storage;

    const degraded = acquireDemoIdentitySlot({
      now: () => nowMs,
      tabId: 'tab-broken',
      sessionStorage: brokenStorage,
      localStorage: brokenStorage,
      registerPagehide: false,
    });
    expect(degraded.identity).toEqual({
      slot: 1,
      sub: 'demo-user-1',
      displayName: '演示用户 1',
      avatarText: '1',
    });
    expect(() => degraded.renew()).not.toThrow();
    expect(() => degraded.release()).not.toThrow();
  });

  it('allocates a fresh free slot on Duplicate Tab when cloned sessionStorage slot is still leased, and re-allocates via onSlotChange if a suspended tab loses its lease', () => {
    let nowMs = 1_700_000_000_000;
    const sharedLocal = new MemoryStorage();
    const tab1Session = new MemoryStorage();

    // Tab 1 claims slot 1
    const h1 = acquireDemoIdentitySlot({
      now: () => nowMs,
      tabId: 'tab-1',
      sessionStorage: tab1Session,
      localStorage: sharedLocal,
      registerPagehide: false,
    });
    expect(h1.identity.slot).toBe(1);

    // Browser "Duplicate Tab" clones sessionStorage ('1') while tab-1 lease is still live -> MUST get slot 2!
    const duplicatedSession = new MemoryStorage();
    duplicatedSession.setItem(DEMO_SLOT_SESSION_KEY, tab1Session.getItem(DEMO_SLOT_SESSION_KEY)!);
    const hDup = acquireDemoIdentitySlot({
      now: () => nowMs + 500,
      tabId: 'tab-dup',
      sessionStorage: duplicatedSession,
      localStorage: sharedLocal,
      registerPagehide: false,
    });
    expect(hDup.identity).toEqual({
      slot: 2,
      sub: 'demo-user-2',
      displayName: '演示用户 2',
      avatarText: '2',
    });
    expect(duplicatedSession.getItem(DEMO_SLOT_SESSION_KEY)).toBe('2');

    // Suspended tab-1 wakes up AFTER its 45s lease expired and tab-3 already claimed slot 1 -> renew() moves tab-1 to slot 3 and notifies onSlotChange
    const changedSlots: number[] = [];
    h1.release();
    const hSuspended = acquireDemoIdentitySlot({
      now: () => nowMs,
      tabId: 'tab-suspended',
      sessionStorage: tab1Session,
      localStorage: sharedLocal,
      registerPagehide: false,
      heartbeatMs: 0,
      onSlotChange: (next) => changedSlots.push(next.slot),
    });
    expect(hSuspended.identity.slot).toBe(1);

    // Advance past TTL so tab-suspended expires, keep hDup renewed, and let tab-3 claim slot 1
    nowMs += DEMO_LEASE_TTL_MS + 1000;
    hDup.renew();
    const h3 = acquireDemoIdentitySlot({
      now: () => nowMs,
      tabId: 'tab-3',
      sessionStorage: new MemoryStorage(),
      localStorage: sharedLocal,
      registerPagehide: false,
    });
    expect(h3.identity.slot).toBe(1);

    // Suspended tab resumes & calls renew() -> detects slot 1 taken by tab-3, moves cleanly to slot 3!
    hSuspended.renew();
    expect(hSuspended.identity.slot).toBe(3);
    expect(changedSlots).toEqual([3]);
    expect(tab1Session.getItem(DEMO_SLOT_SESSION_KEY)).toBe('3');

    hDup.release();
    h3.release();
    hSuspended.release();
  });
});
