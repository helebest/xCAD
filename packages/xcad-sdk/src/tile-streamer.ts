import type { SharedXcfWorkerBridge, XcfIndexedPayload, XcfTileMeta } from 'xcad-wasm-worker';
import type { CadCamera } from './camera.js';
import type { TileStreamProgress } from './types.js';

export const MAX_TILE_CONCURRENCY = 4;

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
  private pendingQueue: TileStreamDescriptor[] = [];
  private disposed = false;

  constructor(options: TileStreamerOptions) {
    this.sceneKey = options.sceneKey;
    this.client = options.client;
    this.workerBridge = options.workerBridge;
    this.concurrency = Math.max(1, options.concurrency ?? MAX_TILE_CONCURRENCY);
    this.onTileReady = options.onTileReady;
    this.onTileError = options.onTileError ?? null;
    this.onProgress = options.onProgress ?? null;
    for (const tile of options.tiles) {
      this.tilesById.set(tile.tileId, tile);
    }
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
   * Computes visible RTE viewport bounds from `camera`, aborts panned-away in-flight requests,
   * and enqueues visible unmounted tiles ordered by distance to camera center.
   */
  updateViewport(camera: CadCamera): void {
    if (this.disposed || this.tilesById.size === 0) return;

    const halfWWorld = (camera.viewportWidth * 0.5) / Math.max(1e-9, camera.scale);
    const halfHWorld = (camera.viewportHeight * 0.5) / Math.max(1e-9, camera.scale);
    const cxRte = camera.centerX - camera.originX;
    const cyRte = camera.centerY - camera.originY;
    const viewRte: [number, number, number, number] = [
      cxRte - halfWWorld,
      cyRte - halfHWorld,
      cxRte + halfWWorld,
      cyRte + halfHWorld,
    ];

    // 1. Abort any in-flight tile whose bbox no longer intersects the visible viewport.
    for (const [tileId, controller] of Array.from(this.inFlight.entries())) {
      const desc = this.tilesById.get(tileId);
      if (!desc || !rectsIntersect(desc.bboxRte, viewRte)) {
        controller.abort();
        this.inFlight.delete(tileId);
      }
    }

    // 2. Gather visible unmounted & non-in-flight tiles and sort by ascending distance to camera center.
    const candidates: Array<{ desc: TileStreamDescriptor; distSq: number }> = [];
    for (const desc of this.tilesById.values()) {
      if (this.mountedTileIds.has(desc.tileId)) continue;
      if (this.inFlight.has(desc.tileId)) continue;
      if (!rectsIntersect(desc.bboxRte, viewRte)) continue;
      candidates.push({
        desc,
        distSq: distSqToTileCenter(cxRte, cyRte, desc.bboxRte),
      });
    }

    candidates.sort((a, b) => {
      if (a.distSq !== b.distSq) return a.distSq - b.distSq;
      return a.desc.hilbertCode - b.desc.hilbertCode;
    });

    this.pendingQueue = candidates.map((c) => c.desc);
    this.pumpQueue();
    this.emitProgress();
  }

  private emitProgress(): void {
    this.onProgress?.(this.getProgress());
  }

  private pumpQueue(): void {
    if (this.disposed) return;
    while (this.inFlight.size < this.concurrency && this.pendingQueue.length > 0) {
      const next = this.pendingQueue.shift()!;
      if (this.mountedTileIds.has(next.tileId) || this.inFlight.has(next.tileId)) {
        continue;
      }
      this.startTileFetch(next);
    }
  }

  private startTileFetch(desc: TileStreamDescriptor): void {
    const ac = new AbortController();
    this.inFlight.set(desc.tileId, ac);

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
    this.mountedTileIds.clear();
  }
}
