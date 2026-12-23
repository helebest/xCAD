export const DEMO_SLOT_SESSION_KEY = 'xcad-demo-slot-v1';
export const DEMO_LEASES_LOCAL_KEY = 'xcad-demo-active-leases-v1';
export const DEMO_LEASE_HEARTBEAT_MS = 15_000;
export const DEMO_LEASE_TTL_MS = 45_000;

export interface DemoIdentitySlot {
  slot: number;
  sub: string;
  displayName: string;
  avatarText: string;
}

export interface DemoIdentityLeaseHandle {
  identity: DemoIdentitySlot;
  renew: () => void;
  release: () => void;
}

export interface AcquireDemoIdentitySlotOptions {
  now?: () => number;
  tabId?: string;
  sessionStorage?: Storage | null;
  localStorage?: Storage | null;
  registerPagehide?: boolean;
  heartbeatMs?: number;
  ttlMs?: number;
  onSlotChange?: (next: DemoIdentitySlot) => void;
}

interface LeaseEntry {
  slot: number;
  expiresAt: number;
}

type LeaseMap = Record<string, LeaseEntry>;

function makeDemoIdentity(slot: number): DemoIdentitySlot {
  const safeSlot = Number.isInteger(slot) && slot >= 1 ? slot : 1;
  return {
    slot: safeSlot,
    sub: `demo-user-${safeSlot}`,
    displayName: `演示用户 ${safeSlot}`,
    avatarText: String(safeSlot),
  };
}

function generateTabId(): string {
  try {
    if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') {
      return crypto.randomUUID();
    }
  } catch {
    // Fallback below when crypto.randomUUID is unavailable.
  }
  return `tab-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
}

function safeGetStorage(kind: 'sessionStorage' | 'localStorage'): Storage | null {
  try {
    if (typeof window === 'undefined') return null;
    return window[kind] ?? null;
  } catch {
    return null;
  }
}

function readLiveLeases(storage: Storage | null, nowMs: number): LeaseMap {
  if (!storage) return {};
  try {
    const raw = storage.getItem(DEMO_LEASES_LOCAL_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return {};
    const live: LeaseMap = {};
    for (const [id, entry] of Object.entries(parsed as Record<string, unknown>)) {
      if (!entry || typeof entry !== 'object') continue;
      const slot = (entry as { slot?: unknown }).slot;
      const expiresAt = (entry as { expiresAt?: unknown }).expiresAt;
      if (
        typeof slot === 'number' &&
        Number.isInteger(slot) &&
        slot >= 1 &&
        typeof expiresAt === 'number' &&
        Number.isFinite(expiresAt) &&
        expiresAt > nowMs
      ) {
        live[id] = { slot, expiresAt };
      }
    }
    return live;
  } catch {
    return {};
  }
}

function writeLeases(storage: Storage | null, leases: LeaseMap): void {
  if (!storage) return;
  try {
    if (Object.keys(leases).length === 0) {
      storage.removeItem(DEMO_LEASES_LOCAL_KEY);
    } else {
      storage.setItem(DEMO_LEASES_LOCAL_KEY, JSON.stringify(leases));
    }
  } catch {
    // Private browsing / quota errors degrade silently.
  }
}

function readSavedSessionSlot(storage: Storage | null): number | null {
  if (!storage) return null;
  try {
    const raw = storage.getItem(DEMO_SLOT_SESSION_KEY);
    if (!raw) return null;
    const parsed = Number.parseInt(raw.trim(), 10);
    return Number.isInteger(parsed) && parsed >= 1 ? parsed : null;
  } catch {
    return null;
  }
}

function writeSavedSessionSlot(storage: Storage | null, slot: number): void {
  if (!storage) return;
  try {
    storage.setItem(DEMO_SLOT_SESSION_KEY, String(slot));
  } catch {
    // Ignore storage write errors in restricted browsing contexts.
  }
}

/**
 * Zero-backend multi-tab `1..9` (and `10+` overflow) demo identity allocator for `open` mode:
 * - Reuses `sessionStorage['xcad-demo-slot-v1']` across F5 refreshes so annotation authorship stays stable.
 * - Tracks live tab leases in `localStorage['xcad-demo-active-leases-v1']` with heartbeat renewal & `pagehide` release.
 * - Degrades silently to slot `1` with zero exceptions if browser storage is blocked or full.
 */
export function acquireDemoIdentitySlot(
  options: AcquireDemoIdentitySlotOptions = {},
): DemoIdentityLeaseHandle {
  const now = options.now ?? (() => Date.now());
  const tabId = options.tabId ?? generateTabId();
  const sessStorage =
    options.sessionStorage !== undefined ? options.sessionStorage : safeGetStorage('sessionStorage');
  const locStorage =
    options.localStorage !== undefined ? options.localStorage : safeGetStorage('localStorage');
  const heartbeatMs = options.heartbeatMs ?? DEMO_LEASE_HEARTBEAT_MS;
  const ttlMs = options.ttlMs ?? DEMO_LEASE_TTL_MS;
  const registerPagehide = options.registerPagehide ?? true;

  const initialNow = now();
  const leases = readLiveLeases(locStorage, initialNow);

  const collectUsedByOtherTabs = (leaseMap: LeaseMap): Set<number> => {
    const used = new Set<number>();
    for (const [id, entry] of Object.entries(leaseMap)) {
      if (id !== tabId) {
        used.add(entry.slot);
      }
    }
    return used;
  };

  const pickSmallestFreeSlot = (used: ReadonlySet<number>): number => {
    let candidate = 1;
    while (used.has(candidate)) {
      candidate += 1;
    }
    return candidate;
  };

  const usedByOtherTabs = collectUsedByOtherTabs(leases);
  const savedSlot = readSavedSessionSlot(sessStorage);
  // Reuse savedSlot across F5 reload (when pagehide released this tab's old lease),
  // but allocate a fresh free slot on Duplicate Tab when another live tab still holds savedSlot.
  const slot =
    savedSlot !== null && !usedByOtherTabs.has(savedSlot)
      ? savedSlot
      : pickSmallestFreeSlot(usedByOtherTabs);
  writeSavedSessionSlot(sessStorage, slot);

  leases[tabId] = { slot, expiresAt: initialNow + ttlMs };
  writeLeases(locStorage, leases);

  const handle: DemoIdentityLeaseHandle = {
    identity: makeDemoIdentity(slot),
    renew: () => {},
    release: () => {},
  };
  let released = false;
  let timerId: ReturnType<typeof setInterval> | null = null;

  const renew = (): void => {
    if (released) return;
    const currentNow = now();
    const currentLeases = readLiveLeases(locStorage, currentNow);
    const otherUsed = collectUsedByOtherTabs(currentLeases);
    if (otherUsed.has(handle.identity.slot)) {
      const nextSlot = pickSmallestFreeSlot(otherUsed);
      writeSavedSessionSlot(sessStorage, nextSlot);
      handle.identity = makeDemoIdentity(nextSlot);
      currentLeases[tabId] = { slot: nextSlot, expiresAt: currentNow + ttlMs };
      writeLeases(locStorage, currentLeases);
      options.onSlotChange?.(handle.identity);
      return;
    }
    currentLeases[tabId] = { slot: handle.identity.slot, expiresAt: currentNow + ttlMs };
    writeLeases(locStorage, currentLeases);
  };

  const releaseLeaseEntry = (): void => {
    const currentNow = now();
    const currentLeases = readLiveLeases(locStorage, currentNow);
    delete currentLeases[tabId];
    writeLeases(locStorage, currentLeases);
  };

  const handlePageHide = (): void => {
    releaseLeaseEntry();
  };

  const handlePageShow = (): void => {
    if (!released) {
      renew();
    }
  };

  if (heartbeatMs > 0) {
    timerId = setInterval(() => {
      renew();
    }, heartbeatMs);
  }

  if (registerPagehide && typeof window !== 'undefined') {
    window.addEventListener('pagehide', handlePageHide);
    window.addEventListener('pageshow', handlePageShow);
  }

  const release = (): void => {
    if (released) return;
    released = true;
    if (timerId !== null) {
      clearInterval(timerId);
      timerId = null;
    }
    if (registerPagehide && typeof window !== 'undefined') {
      window.removeEventListener('pagehide', handlePageHide);
      window.removeEventListener('pageshow', handlePageShow);
    }
    releaseLeaseEntry();
  };

  handle.renew = renew;
  handle.release = release;
  return handle;
}
