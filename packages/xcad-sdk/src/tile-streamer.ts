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
  private readonly _maxConcurrency: number;
  private _activeCount = 0;
  private readonly _waiters = new Set<() => void>();

  constructor(maxConcurrency = MAX_GLOBAL_TILE_CONCURRENCY) {
    this._maxConcurrency = Math.max(1, maxConcurrency);
  }

  getActiveCount(): number {
    return this._activeCount;
  }

  getMaxConcurrency(): number {
    return this._maxConcurrency;
  }

  tryAcquire(onSlotAvailable: () => void): boolean {
    if (this._activeCount < this._maxConcurrency) {
      this._activeCount += 1;
      return true;
    }
    this._waiters.add(onSlotAvailable);
    return false;
  }

  /** Accounts for already-in-flight fetches adopted when a streamer attaches to this limiter. */
  chargeInFlight(count = 1): void {
    const safe = Math.max(0, Math.floor(count));
    this._activeCount += safe;
  }

  release(): void {
    if (this._activeCount > 0) {
      this._activeCount -= 1;
    }
    if (this._activeCount < this._maxConcurrency && this._waiters.size > 0) {
      const nextWaiters = Array.from(this._waiters);
      this._waiters.clear();
      for (const wake of nextWaiters) {
        if (this._activeCount >= this._maxConcurrency) {
          this._waiters.add(wake);
        } else {
          wake();
        }
      }
    }
  }

  removeWaiter(onSlotAvailable: () => void): void {
    this._waiters.delete(onSlotAvailable);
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
  private readonly _sceneKey: string;
  private readonly _tilesById = new Map<number, TileStreamDescriptor>();
  private readonly _client: TileFetchClientLike;
  private readonly _workerBridge: Pick<SharedXcfWorkerBridge, 'mountTile'>;
  private readonly _concurrency: number;
  private readonly _onTileReady: (tileId: number, indexedTile: XcfIndexedPayload) => void;
  private readonly _onTileError: ((tileId: number, err: Error) => void) | null;
  private readonly _onProgress: ((progress: TileStreamProgress) => void) | null;

  private readonly _mountedTileIds = new Set<number>();
  private readonly _inFlight = new Map<number, AbortController>();
  private readonly _inFlightLimiters = new Map<AbortController, GlobalTileConcurrencyLimiter | null>();
  private _pendingQueue: TileStreamDescriptor[] = [];
  private _globalLimiter: GlobalTileConcurrencyLimiter | null;
  private readonly _onGlobalSlotAvailableBound: () => void;
  private _disposed = false;

  constructor(options: TileStreamerOptions) {
    this._sceneKey = options.sceneKey;
    this._client = options.client;
    this._workerBridge = options.workerBridge;
    this._concurrency = Math.max(1, options.concurrency ?? MAX_TILE_CONCURRENCY);
    this._globalLimiter = options.globalLimiter ?? null;
    this._onTileReady = options.onTileReady;
    this._onTileError = options.onTileError ?? null;
    this._onProgress = options.onProgress ?? null;
    this._onGlobalSlotAvailableBound = () => {
      this._pumpQueue();
    };
    for (const tile of options.tiles) {
      this._tilesById.set(tile.tileId, tile);
    }
  }

  setGlobalLimiter(limiter: GlobalTileConcurrencyLimiter | null): void {
    if (this._globalLimiter === limiter) return;
    this._globalLimiter?.removeWaiter(this._onGlobalSlotAvailableBound);
    this._globalLimiter = limiter;
    if (this._inFlight.size > 0) {
      for (const ac of this._inFlight.values()) {
        const owner = this._inFlightLimiters.get(ac) ?? null;
        if (owner !== limiter) {
          owner?.release();
          if (limiter) {
            limiter.chargeInFlight(1);
          }
          this._inFlightLimiters.set(ac, limiter);
        }
      }
    }
    if (!this._disposed && this._pendingQueue.length > 0) {
      this._pumpQueue();
    }
  }

  isSyncing(): boolean {
    return this._inFlight.size > 0 || this._pendingQueue.length > 0;
  }

  getProgress(): TileStreamProgress {
    return {
      totalTiles: this._tilesById.size,
      mountedTiles: this._mountedTileIds.size,
      inFlightTiles: this._inFlight.size,
      pendingTiles: this._pendingQueue.length,
    };
  }

  getMountedTileIds(): number[] {
    return Array.from(this._mountedTileIds);
  }

  getInFlightTileIds(): number[] {
    return Array.from(this._inFlight.keys());
  }

  markTileMounted(tileId: number): void {
    this._mountedTileIds.add(tileId);
  }

  /**
   * Returns `true` when any unmounted tile intersecting `bboxRte` is actively in-flight or queued.
   * Used by the progressive-tile-aware `vol=3` problem snapshot helper to wait briefly (`<= 300ms`)
   * for crisp detail tiles before cropping.
   */
  hasPendingOrInFlightTilesIntersectingRte(
    bboxRte: readonly [number, number, number, number],
  ): boolean {
    if (this._disposed || this._tilesById.size === 0) return false;
    for (const tileId of this._inFlight.keys()) {
      const desc = this._tilesById.get(tileId);
      if (desc && !this._mountedTileIds.has(tileId) && rectsIntersect(desc.bboxRte, bboxRte)) {
        return true;
      }
    }
    for (const desc of this._pendingQueue) {
      if (!this._mountedTileIds.has(desc.tileId) && rectsIntersect(desc.bboxRte, bboxRte)) {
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
    if (this._disposed || this._tilesById.size === 0) return;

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
    if (this._disposed || this._tilesById.size === 0) return;

    const prefetchOffscreen = Boolean(options.prefetchOffscreen);
    const cxRte = (viewRte[0] + viewRte[2]) * 0.5;
    const cyRte = (viewRte[1] + viewRte[3]) * 0.5;

    // 1. Abort any in-flight tile whose bbox no longer intersects the visible viewport (unless prefetching full extent).
    if (!prefetchOffscreen) {
      for (const [tileId, controller] of Array.from(this._inFlight.entries())) {
        const desc = this._tilesById.get(tileId);
        if (!desc || !rectsIntersect(desc.bboxRte, viewRte)) {
          controller.abort();
          this._inFlight.delete(tileId);
        }
      }
    }

    // 2. Gather visible unmounted & non-in-flight tiles first, followed by optional lower-priority offscreen tiles.
    const visibleCandidates: Array<{ desc: TileStreamDescriptor; distSq: number }> = [];
    const offscreenCandidates: Array<{ desc: TileStreamDescriptor; distSq: number }> = [];
    for (const desc of this._tilesById.values()) {
      if (this._mountedTileIds.has(desc.tileId)) continue;
      if (this._inFlight.has(desc.tileId)) continue;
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

    this._pendingQueue = [
      ...visibleCandidates.map((c) => c.desc),
      ...offscreenCandidates.map((c) => c.desc),
    ];
    this._pumpQueue();
    this._emitProgress();
  }

  private _emitProgress(): void {
    this._onProgress?.(this.getProgress());
  }

  private _pumpQueue(): void {
    if (this._disposed) return;
    while (this._inFlight.size < this._concurrency && this._pendingQueue.length > 0) {
      const next = this._pendingQueue[0]!;
      if (this._mountedTileIds.has(next.tileId) || this._inFlight.has(next.tileId)) {
        this._pendingQueue.shift();
        continue;
      }
      const limiter = this._globalLimiter;
      if (limiter && !limiter.tryAcquire(this._onGlobalSlotAvailableBound)) {
        break;
      }
      this._pendingQueue.shift();
      this._startTileFetch(next, limiter);
    }
  }

  private _startTileFetch(
    desc: TileStreamDescriptor,
    acquiredLimiter: GlobalTileConcurrencyLimiter | null,
  ): void {
    const ac = new AbortController();
    this._inFlight.set(desc.tileId, ac);
    this._inFlightLimiters.set(ac, acquiredLimiter);

    void (async () => {
      try {
        const rawBuf = await this._client.fetchTileXcf(desc.tileUrl, ac.signal);
        if (this._disposed || ac.signal.aborted) return;
        const indexed = await this._workerBridge.mountTile(
          this._sceneKey,
          desc.tileId,
          rawBuf,
          desc.etagXxh3Hex,
        );
        if (this._disposed || ac.signal.aborted) return;
        this._onTileReady(desc.tileId, indexed);
        this._mountedTileIds.add(desc.tileId);
      } catch (err) {
        const isAbort =
          ac.signal.aborted ||
          (err instanceof Error && err.name === 'AbortError');
        if (!isAbort && !this._disposed) {
          this._onTileError?.(desc.tileId, err instanceof Error ? err : new Error(String(err)));
        }
      } finally {
        if (this._inFlight.get(desc.tileId) === ac) {
          this._inFlight.delete(desc.tileId);
        }
        const ownerLimiter = this._inFlightLimiters.get(ac) ?? null;
        this._inFlightLimiters.delete(ac);
        ownerLimiter?.release();
        if (!this._disposed) {
          this._pumpQueue();
          this._emitProgress();
        }
      }
    })();
  }

  /** Suspends active background streaming (aborts in-flight fetches & clears pending queue while keeping mounted tiles). */
  suspend(): void {
    this.cancelAll();
    if (!this._disposed) {
      this._emitProgress();
    }
  }

  cancelAll(): void {
    this._globalLimiter?.removeWaiter(this._onGlobalSlotAvailableBound);
    for (const ac of this._inFlight.values()) {
      ac.abort();
    }
    this._inFlight.clear();
    this._pendingQueue = [];
  }

  dispose(): void {
    if (this._disposed) return;
    this._disposed = true;
    this.cancelAll();
    this._globalLimiter = null;
    this._mountedTileIds.clear();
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
  private readonly _limiter: GlobalTileConcurrencyLimiter;
  private readonly _onSyncStateChange: ((tilesSyncing: boolean) => void) | null;
  private _targets: MultiSceneSheetStreamTarget[] = [];
  private _tilesSyncing = false;
  private _disposed = false;

  constructor(options: MultiSceneTileSchedulerOptions = {}) {
    this._limiter = new GlobalTileConcurrencyLimiter(
      options.maxGlobalConcurrency ?? MAX_GLOBAL_TILE_CONCURRENCY,
    );
    this._onSyncStateChange = options.onSyncStateChange ?? null;
  }

  getActiveSceneKeys(): string[] {
    return this._targets.map((t) => t.sceneKey);
  }

  isTilesSyncing(): boolean {
    return this._tilesSyncing;
  }

  setActiveSheets(sheets: readonly MultiSceneSheetStreamTarget[]): void {
    if (this._disposed) return;
    const nextStreamers = new Set<TileStreamer>();
    for (const s of sheets) {
      if (s.streamer) nextStreamers.add(s.streamer);
    }
    for (const prev of this._targets) {
      if (prev.streamer && !nextStreamers.has(prev.streamer)) {
        prev.streamer.setGlobalLimiter(null);
      }
    }
    this._targets = sheets.map((s) => ({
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
    for (const s of this._targets) {
      s.streamer?.setGlobalLimiter(this._limiter);
    }
    this._recomputeSyncState();
  }

  updateCamera(baseCamera: CadCamera): void {
    if (this._disposed) return;
    for (const target of this._targets) {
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
    this._recomputeSyncState();
  }

  notifyStreamerProgress(): void {
    if (this._disposed) return;
    this._recomputeSyncState();
  }

  private _recomputeSyncState(): void {
    let syncing = false;
    for (const t of this._targets) {
      if (t.streamer?.isSyncing()) {
        syncing = true;
        break;
      }
    }
    if (syncing !== this._tilesSyncing) {
      this._tilesSyncing = syncing;
      this._onSyncStateChange?.(syncing);
    }
  }

  clear(): void {
    for (const prev of this._targets) {
      prev.streamer?.setGlobalLimiter(null);
    }
    this._targets = [];
    this._recomputeSyncState();
  }

  dispose(): void {
    if (this._disposed) return;
    this._disposed = true;
    this.clear();
  }
}
