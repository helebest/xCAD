import type {
  SharedXcfWorkerBridge,
  XcfIndexedPayload,
  XcfSubframeEntry,
  XcfTileMeta,
} from 'xcad-wasm-worker';
import type { CadCamera } from './camera.js';
import { mapCameraViewportToSheetRteRect } from './compare-overlay.js';
import type { SheetAlignmentTransform, TileStreamProgress } from './types.js';

export const MAX_TILE_CONCURRENCY = 4;
/** Global maximum concurrent tile fetches across all active compare/overlay sheets. */
export const MAX_GLOBAL_TILE_CONCURRENCY = 6;

export class GlobalTileConcurrencyLimiter {
  private readonly maxConcurrency: number;
  private activeCount = 0;
  private readonly waiters = new Set<() => void>();

  constructor(maxConcurrency = MAX_GLOBAL_TILE_CONCURRENCY) {
    this.maxConcurrency = Math.max(1, maxConcurrency);
  }

  getActiveCount(): number {
    return this.activeCount;
  }

  getMaxConcurrency(): number {
    return this.maxConcurrency;
  }

  tryAcquire(onSlotAvailable: () => void): boolean {
    if (this.activeCount < this.maxConcurrency) {
      this.activeCount += 1;
      return true;
    }
    this.waiters.add(onSlotAvailable);
    return false;
  }

  /** Accounts for already-in-flight fetches adopted when a streamer attaches to this limiter. */
  chargeInFlight(count = 1): void {
    const safe = Math.max(0, Math.floor(count));
    this.activeCount += safe;
  }

  release(): void {
    if (this.activeCount > 0) {
      this.activeCount -= 1;
    }
    if (this.activeCount < this.maxConcurrency && this.waiters.size > 0) {
      const nextWaiters = Array.from(this.waiters);
      this.waiters.clear();
      for (const wake of nextWaiters) {
        if (this.activeCount >= this.maxConcurrency) {
          this.waiters.add(wake);
        } else {
          wake();
        }
      }
    }
  }

  removeWaiter(onSlotAvailable: () => void): void {
    this.waiters.delete(onSlotAvailable);
  }
}

export interface TileFetchClientLike {
  fetchTileXcf(tileUrl: string, signal?: AbortSignal): Promise<ArrayBuffer>;
}

export interface TileStreamDescriptor {
  tileId: number;
  bboxRte: [number, number, number, number];
  etagXxh3Hex: string;
  tileUrl: string;
  hilbertCode: number;
}

export interface TileStreamerOptions {
  sceneKey: string;
  tiles: readonly TileStreamDescriptor[];
  client: TileFetchClientLike;
  workerBridge: Pick<SharedXcfWorkerBridge, 'mountTile'>;
  concurrency?: number;
  globalLimiter?: GlobalTileConcurrencyLimiter;
  onTileReady: (tileId: number, indexedTile: XcfIndexedPayload) => void;
  onTileError?: (tileId: number, err: Error) => void;
  onProgress?: (progress: TileStreamProgress) => void;
}

export function buildTileDescriptorsFromLod0(
  docId: string,
  layoutId: string,
  lod0Tiles: readonly XcfTileMeta[],
): TileStreamDescriptor[] {
  return lod0Tiles.map((t) => ({
    tileId: t.tileId,
    bboxRte: t.bboxRte,
    etagXxh3Hex: t.etagXxh3Hex,
    hilbertCode: t.hilbertCode,
    tileUrl: `/api/v1/drawings/${encodeURIComponent(docId)}/layouts/${encodeURIComponent(layoutId)}/tiles/${t.tileId}/xcf`,
  }));
}

/**
 * Builds `TileStreamDescriptor[]` from `TAG_SUBF` `Tile` sub-frame entries inside a
 * single-file `ProgressiveArchive` `.xcf` container.
 */
export function buildTileDescriptorsFromArchive(
  subframeTiles: readonly XcfSubframeEntry[],
): TileStreamDescriptor[] {
  return subframeTiles.map((t) => ({
    tileId: t.tileId,
    bboxRte: t.bboxRte,
    etagXxh3Hex: t.etagXxh3Hex,
    hilbertCode: t.hilbertCode,
    tileUrl: `xcf-subframe://${t.tileId}@${t.fileOffset}+${t.byteLen}`,
  }));
}

function rectsIntersect(
  a: readonly [number, number, number, number],
  b: readonly [number, number, number, number],
): boolean {
  return a[0] <= b[2] && a[2] >= b[0] && a[1] <= b[3] && a[3] >= b[1];
}

function distSqToTileCenter(
  cx: number,
  cy: number,
  bbox: readonly [number, number, number, number],
): number {
  const tx = (bbox[0] + bbox[2]) * 0.5;
  const ty = (bbox[1] + bbox[3]) * 0.5;
  const dx = tx - cx;
  const dy = ty - cy;
  return dx * dx + dy * dy;
}

/**
 * Viewport-driven progressive tile streamer for `ProgressiveLod0(1)` scenes:
 * - Renders `LOD0` immediately while streaming intersecting `ProgressiveTile(2)` tiles
 * - Orders intersecting tiles strictly by ascending distance to camera center
 * - Caps concurrent downloads at `concurrency = 4`
 * - Immediately calls `AbortController.abort()` on in-flight tiles that pan outside the viewport
 * - Delegates `origin_f64` + `checksum_xxh3` verification to `SharedXcfWorkerBridge.mountTile`
 */
export class TileStreamer {
  private readonly sceneKey: string;
  private readonly tilesById = new Map<number, TileStreamDescriptor>();
  private readonly client: TileFetchClientLike;
  private readonly workerBridge: Pick<SharedXcfWorkerBridge, 'mountTile'>;
  private readonly concurrency: number;
  private readonly onTileReady: (tileId: number, indexedTile: XcfIndexedPayload) => void;
  private readonly onTileError: ((tileId: number, err: Error) => void) | null;
  private readonly onProgress: ((progress: TileStreamProgress) => void) | null;

  private readonly mountedTileIds = new Set<number>();
  private readonly inFlight = new Map<number, AbortController>();
  private readonly inFlightLimiters = new Map<AbortController, GlobalTileConcurrencyLimiter | null>();
  private pendingQueue: TileStreamDescriptor[] = [];
  private globalLimiter: GlobalTileConcurrencyLimiter | null;
  private readonly onGlobalSlotAvailableBound: () => void;
  private disposed = false;

  constructor(options: TileStreamerOptions) {
    this.sceneKey = options.sceneKey;
    this.client = options.client;
    this.workerBridge = options.workerBridge;
    this.concurrency = Math.max(1, options.concurrency ?? MAX_TILE_CONCURRENCY);
    this.globalLimiter = options.globalLimiter ?? null;
    this.onTileReady = options.onTileReady;
    this.onTileError = options.onTileError ?? null;
    this.onProgress = options.onProgress ?? null;
    this.onGlobalSlotAvailableBound = () => {
      this.pumpQueue();
    };
    for (const tile of options.tiles) {
      this.tilesById.set(tile.tileId, tile);
    }
  }

  setGlobalLimiter(limiter: GlobalTileConcurrencyLimiter | null): void {
    if (this.globalLimiter === limiter) return;
    this.globalLimiter?.removeWaiter(this.onGlobalSlotAvailableBound);
    this.globalLimiter = limiter;
    if (this.inFlight.size > 0) {
      for (const ac of this.inFlight.values()) {
        const owner = this.inFlightLimiters.get(ac) ?? null;
        if (owner !== limiter) {
          owner?.release();
          if (limiter) {
            limiter.chargeInFlight(1);
          }
          this.inFlightLimiters.set(ac, limiter);
        }
      }
    }
    if (!this.disposed && this.pendingQueue.length > 0) {
      this.pumpQueue();
    }
  }

  isSyncing(): boolean {
    return this.inFlight.size > 0 || this.pendingQueue.length > 0;
  }

  getProgress(): TileStreamProgress {
    return {
      totalTiles: this.tilesById.size,
      mountedTiles: this.mountedTileIds.size,
      inFlightTiles: this.inFlight.size,
      pendingTiles: this.pendingQueue.length,
    };
  }

  getMountedTileIds(): number[] {
    return Array.from(this.mountedTileIds);
  }

  getInFlightTileIds(): number[] {
    return Array.from(this.inFlight.keys());
  }

  markTileMounted(tileId: number): void {
    this.mountedTileIds.add(tileId);
  }

  /**
   * Returns `true` when any unmounted tile intersecting `bboxRte` is actively in-flight or queued.
   * Used by the progressive-tile-aware `vol=3` problem snapshot helper to wait briefly (`<= 300ms`)
   * for crisp detail tiles before cropping.
   */
  hasPendingOrInFlightTilesIntersectingRte(
    bboxRte: readonly [number, number, number, number],
  ): boolean {
    if (this.disposed || this.tilesById.size === 0) return false;
    for (const tileId of this.inFlight.keys()) {
      const desc = this.tilesById.get(tileId);
      if (desc && !this.mountedTileIds.has(tileId) && rectsIntersect(desc.bboxRte, bboxRte)) {
        return true;
      }
    }
    for (const desc of this.pendingQueue) {
      if (!this.mountedTileIds.has(desc.tileId) && rectsIntersect(desc.bboxRte, bboxRte)) {
        return true;
      }
    }
    return false;
  }

  /**
   * Computes visible RTE viewport bounds from `camera`, aborts panned-away in-flight requests,
   * and enqueues visible unmounted tiles ordered by distance to camera center.
   */
  updateViewport(camera: CadCamera): void {
    if (this.disposed || this.tilesById.size === 0) return;

    const [minX, minY, maxX, maxY] = camera.getVisibleWorldBbox();
    const viewRte: [number, number, number, number] = [
      minX - camera.originX,
      minY - camera.originY,
      maxX - camera.originX,
      maxY - camera.originY,
    ];
    this.updateViewportRect(viewRte);
  }

  /**
   * Drives progressive tile streaming directly from an explicit local RTE bounding rect
   * `[minX, minY, maxX, maxY]` (used by `MultiSceneTileScheduler` after `T_align^{-1}` mapping).
   * When `prefetchOffscreen` is true (Diff Mode), visible tiles remain highest priority and
   * remaining offscreen tiles are queued behind them so full-extent hotspot scans reach parity.
   */
  updateViewportRect(
    viewRte: readonly [number, number, number, number],
    options: { prefetchOffscreen?: boolean } = {},
  ): void {
    if (this.disposed || this.tilesById.size === 0) return;

    const prefetchOffscreen = Boolean(options.prefetchOffscreen);
    const cxRte = (viewRte[0] + viewRte[2]) * 0.5;
    const cyRte = (viewRte[1] + viewRte[3]) * 0.5;

    // 1. Abort any in-flight tile whose bbox no longer intersects the visible viewport (unless prefetching full extent).
    if (!prefetchOffscreen) {
      for (const [tileId, controller] of Array.from(this.inFlight.entries())) {
        const desc = this.tilesById.get(tileId);
        if (!desc || !rectsIntersect(desc.bboxRte, viewRte)) {
          controller.abort();
          this.inFlight.delete(tileId);
        }
      }
    }

    // 2. Gather visible unmounted & non-in-flight tiles first, followed by optional lower-priority offscreen tiles.
    const visibleCandidates: Array<{ desc: TileStreamDescriptor; distSq: number }> = [];
    const offscreenCandidates: Array<{ desc: TileStreamDescriptor; distSq: number }> = [];
    for (const desc of this.tilesById.values()) {
      if (this.mountedTileIds.has(desc.tileId)) continue;
      if (this.inFlight.has(desc.tileId)) continue;
      const distSq = distSqToTileCenter(cxRte, cyRte, desc.bboxRte);
      if (rectsIntersect(desc.bboxRte, viewRte)) {
        visibleCandidates.push({ desc, distSq });
      } else if (prefetchOffscreen) {
        offscreenCandidates.push({ desc, distSq });
      }
    }

    const byDistThenHilbert = (
      a: { desc: TileStreamDescriptor; distSq: number },
      b: { desc: TileStreamDescriptor; distSq: number },
    ) => (a.distSq !== b.distSq ? a.distSq - b.distSq : a.desc.hilbertCode - b.desc.hilbertCode);
    visibleCandidates.sort(byDistThenHilbert);
    offscreenCandidates.sort(byDistThenHilbert);

    this.pendingQueue = [
      ...visibleCandidates.map((c) => c.desc),
      ...offscreenCandidates.map((c) => c.desc),
    ];
    this.pumpQueue();
    this.emitProgress();
  }

  private emitProgress(): void {
    this.onProgress?.(this.getProgress());
  }

  private pumpQueue(): void {
    if (this.disposed) return;
    while (this.inFlight.size < this.concurrency && this.pendingQueue.length > 0) {
      const next = this.pendingQueue[0]!;
      if (this.mountedTileIds.has(next.tileId) || this.inFlight.has(next.tileId)) {
        this.pendingQueue.shift();
        continue;
      }
      const limiter = this.globalLimiter;
      if (limiter && !limiter.tryAcquire(this.onGlobalSlotAvailableBound)) {
        break;
      }
      this.pendingQueue.shift();
      this.startTileFetch(next, limiter);
    }
  }

  private startTileFetch(
    desc: TileStreamDescriptor,
    acquiredLimiter: GlobalTileConcurrencyLimiter | null,
  ): void {
    const ac = new AbortController();
    this.inFlight.set(desc.tileId, ac);
    this.inFlightLimiters.set(ac, acquiredLimiter);

    void (async () => {
      try {
        const rawBuf = await this.client.fetchTileXcf(desc.tileUrl, ac.signal);
        if (this.disposed || ac.signal.aborted) return;
        const indexed = await this.workerBridge.mountTile(
          this.sceneKey,
          desc.tileId,
          rawBuf,
          desc.etagXxh3Hex,
        );
        if (this.disposed || ac.signal.aborted) return;
        this.onTileReady(desc.tileId, indexed);
        this.mountedTileIds.add(desc.tileId);
      } catch (err) {
        const isAbort =
          ac.signal.aborted ||
          (err instanceof Error && err.name === 'AbortError');
        if (!isAbort && !this.disposed) {
          this.onTileError?.(desc.tileId, err instanceof Error ? err : new Error(String(err)));
        }
      } finally {
        if (this.inFlight.get(desc.tileId) === ac) {
          this.inFlight.delete(desc.tileId);
        }
        const ownerLimiter = this.inFlightLimiters.get(ac) ?? null;
        this.inFlightLimiters.delete(ac);
        ownerLimiter?.release();
        if (!this.disposed) {
          this.pumpQueue();
          this.emitProgress();
        }
      }
    })();
  }

  /** Suspends active background streaming (aborts in-flight fetches & clears pending queue while keeping mounted tiles). */
  suspend(): void {
    this.cancelAll();
    if (!this.disposed) {
      this.emitProgress();
    }
  }

  cancelAll(): void {
    this.globalLimiter?.removeWaiter(this.onGlobalSlotAvailableBound);
    for (const ac of this.inFlight.values()) {
      ac.abort();
    }
    this.inFlight.clear();
    this.pendingQueue = [];
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.cancelAll();
    this.globalLimiter = null;
    this.mountedTileIds.clear();
  }
}

export interface MultiSceneSheetStreamTarget {
  sceneKey: string;
  streamer: TileStreamer | null;
  originF64: readonly [number, number];
  alignment: SheetAlignmentTransform;
  prefetchOffscreen?: boolean;
}

export interface MultiSceneTileSchedulerOptions {
  maxGlobalConcurrency?: number;
  onSyncStateChange?: (tilesSyncing: boolean) => void;
}

/**
 * Coordinates progressive `TileStreamer`s across all active compare/overlay sheets:
 * - Enforces a shared global concurrency cap (`MAX_GLOBAL_TILE_CONCURRENCY = 6`)
 * - Maps the main camera viewport corners through each sheet's `T_align_k^{-1}` into local RTE bounds
 * - Tracks aggregate `tilesSyncing` state and emits transitions for automatic hotspot refresh
 */
export class MultiSceneTileScheduler {
  private readonly limiter: GlobalTileConcurrencyLimiter;
  private readonly onSyncStateChange: ((tilesSyncing: boolean) => void) | null;
  private targets: MultiSceneSheetStreamTarget[] = [];
  private tilesSyncing = false;
  private disposed = false;

  constructor(options: MultiSceneTileSchedulerOptions = {}) {
    this.limiter = new GlobalTileConcurrencyLimiter(
      options.maxGlobalConcurrency ?? MAX_GLOBAL_TILE_CONCURRENCY,
    );
    this.onSyncStateChange = options.onSyncStateChange ?? null;
  }

  getActiveSceneKeys(): string[] {
    return this.targets.map((t) => t.sceneKey);
  }

  isTilesSyncing(): boolean {
    return this.tilesSyncing;
  }

  setActiveSheets(sheets: readonly MultiSceneSheetStreamTarget[]): void {
    if (this.disposed) return;
    const nextStreamers = new Set<TileStreamer>();
    for (const s of sheets) {
      if (s.streamer) nextStreamers.add(s.streamer);
    }
    for (const prev of this.targets) {
      if (prev.streamer && !nextStreamers.has(prev.streamer)) {
        prev.streamer.setGlobalLimiter(null);
      }
    }
    this.targets = sheets.map((s) => ({
      sceneKey: s.sceneKey,
      streamer: s.streamer,
      originF64: [s.originF64[0], s.originF64[1]],
      alignment: {
        scale: s.alignment.scale,
        rotationRad: s.alignment.rotationRad,
        translationWcs: [s.alignment.translationWcs[0], s.alignment.translationWcs[1]],
      },
      ...(s.prefetchOffscreen ? { prefetchOffscreen: true } : {}),
    }));
    for (const s of this.targets) {
      s.streamer?.setGlobalLimiter(this.limiter);
    }
    this.recomputeSyncState();
  }

  updateCamera(baseCamera: CadCamera): void {
    if (this.disposed) return;
    for (const target of this.targets) {
      if (!target.streamer) continue;
      const rect = mapCameraViewportToSheetRteRect(
        baseCamera,
        target.originF64,
        target.alignment,
      );
      target.streamer.updateViewportRect(rect, {
        ...(target.prefetchOffscreen ? { prefetchOffscreen: true } : {}),
      });
    }
    this.recomputeSyncState();
  }

  notifyStreamerProgress(): void {
    if (this.disposed) return;
    this.recomputeSyncState();
  }

  private recomputeSyncState(): void {
    let syncing = false;
    for (const t of this.targets) {
      if (t.streamer?.isSyncing()) {
        syncing = true;
        break;
      }
    }
    if (syncing !== this.tilesSyncing) {
      this.tilesSyncing = syncing;
      this.onSyncStateChange?.(syncing);
    }
  }

  clear(): void {
    for (const prev of this.targets) {
      prev.streamer?.setGlobalLimiter(null);
    }
    this.targets = [];
    this.recomputeSyncState();
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.clear();
  }
}
