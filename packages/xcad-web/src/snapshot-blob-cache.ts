import type { XCadClient } from '@xcad/sdk';

interface SnapshotCacheEntry {
  docId: string;
  objectUrl: string;
}

const DEFAULT_MAX_ENTRIES = 32;

/**
 * Authenticated LRU cache for `vol=3` review problem crop snapshots.
 * Fetches PNG bytes strictly through `XCadClient.fetchSnapshotBlob` (carrying Bearer / Open headers)
 * and manages `URL.createObjectURL` / `URL.revokeObjectURL` lifecycle with zero leaks.
 */
export class SnapshotBlobLruCache {
  private readonly maxEntries: number;
  private readonly entries = new Map<string, SnapshotCacheEntry>();
  private readonly inFlight = new Map<string, Promise<string | null>>();

  constructor(maxEntries = DEFAULT_MAX_ENTRIES) {
    this.maxEntries = Math.max(4, maxEntries);
  }

  private static makeKey(docId: string, snapshotHashHex: string): string {
    return `${docId}\u0000${snapshotHashHex}`;
  }

  getCachedUrl(docId: string, snapshotHashHex: string): string | null {
    const key = SnapshotBlobLruCache.makeKey(docId, snapshotHashHex);
    const existing = this.entries.get(key);
    if (!existing) return null;
    // Refresh LRU recency
    this.entries.delete(key);
    this.entries.set(key, existing);
    return existing.objectUrl;
  }

  async getOrFetch(
    client: Pick<XCadClient, 'isDisposed' | 'fetchSnapshotBlob'>,
    docId: string,
    snapshotHashHex: string,
  ): Promise<string | null> {
    if (!docId || !snapshotHashHex || client.isDisposed()) return null;
    const cached = this.getCachedUrl(docId, snapshotHashHex);
    if (cached) return cached;

    const key = SnapshotBlobLruCache.makeKey(docId, snapshotHashHex);
    const pending = this.inFlight.get(key);
    if (pending) return pending;

    const task = (async (): Promise<string | null> => {
      try {
        const blob = await client.fetchSnapshotBlob(docId, snapshotHashHex);
        if (client.isDisposed() || !blob || blob.size === 0) return null;
        if (typeof URL === 'undefined' || typeof URL.createObjectURL !== 'function') {
          return null;
        }
        const objectUrl = URL.createObjectURL(blob);
        this.put(key, { docId, objectUrl });
        return objectUrl;
      } catch {
        return null;
      } finally {
        this.inFlight.delete(key);
      }
    })();

    this.inFlight.set(key, task);
    return task;
  }

  private put(key: string, entry: SnapshotCacheEntry): void {
    const prev = this.entries.get(key);
    if (prev) {
      this.revokeUrlSafe(prev.objectUrl);
      this.entries.delete(key);
    }
    this.entries.set(key, entry);
    while (this.entries.size > this.maxEntries) {
      const oldestKey = this.entries.keys().next().value;
      if (oldestKey === undefined) break;
      const oldest = this.entries.get(oldestKey);
      this.entries.delete(oldestKey);
      if (oldest) this.revokeUrlSafe(oldest.objectUrl);
    }
  }

  revokeDoc(docId: string): void {
    for (const [key, entry] of Array.from(this.entries.entries())) {
      if (entry.docId === docId) {
        this.revokeUrlSafe(entry.objectUrl);
        this.entries.delete(key);
      }
    }
  }

  size(): number {
    return this.entries.size;
  }

  dispose(): void {
    for (const entry of this.entries.values()) {
      this.revokeUrlSafe(entry.objectUrl);
    }
    this.entries.clear();
    this.inFlight.clear();
  }

  private revokeUrlSafe(url: string): void {
    try {
      if (typeof URL !== 'undefined' && typeof URL.revokeObjectURL === 'function') {
        URL.revokeObjectURL(url);
      }
    } catch {
      // Ignore already-revoked URLs.
    }
  }
}
