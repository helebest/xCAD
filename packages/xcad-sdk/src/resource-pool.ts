export const DEFAULT_GPU_BUDGET_BYTES = 512 * 1024 * 1024;
export const DEFAULT_MAX_HOT_SCENES = 6;

export interface GpuResidentHandle {
  readonly sceneKey: string;
  getTrackedGpuBytes(): number;
  isGpuResident(): boolean;
  evictGpuResources(): void;
  restoreGpuResources(): boolean;
  dispose(): void;
}

export interface GpuResourcePoolOptions {
  budgetBytes?: number;
  maxHotScenes?: number;
}

interface PoolEntry {
  _resident: GpuResidentHandle;
  _lastUsedTick: number;
}

/**
 * Tracks exact TypeScript GPU byte allocations across `SharedGpuContext` (atlas/FBOs)
 * and all open `SceneGpuResident` instances (`gl.bufferData` + `gl.texImage2D/3D`),
 * enforcing `budgetBytes` (default `512 MiB`) and `maxHotScenes` (default `6`) via
 * LRU eviction of background scenes while keeping active tab switching `< 16 ms`.
 */
export class GpuResourcePool {
  private readonly _budgetBytes: number;
  private readonly _maxHotScenes: number;
  private readonly _sharedBytes = new Map<string, number>();
  private readonly _scenes = new Map<string, PoolEntry>();
  private readonly _pinCounts = new Map<string, number>();
  private readonly _evictionListeners = new Set<(sceneKey: string) => void>();
  private _activeSceneKey: string | null = null;
  private _tickCounter = 1;
  private _evictedCount = 0;

  constructor(options: GpuResourcePoolOptions = {}) {
    this._budgetBytes = Math.max(1, options.budgetBytes ?? DEFAULT_GPU_BUDGET_BYTES);
    this._maxHotScenes = Math.max(1, options.maxHotScenes ?? DEFAULT_MAX_HOT_SCENES);
  }

  getBudgetBytes(): number {
    return this._budgetBytes;
  }

  getMaxHotScenes(): number {
    return this._maxHotScenes;
  }

  getActiveSceneKey(): string | null {
    return this._activeSceneKey;
  }

  getEvictionCount(): number {
    return this._evictedCount;
  }

  trackSharedBytes(key: string, bytes: number): void {
    const safeBytes = Math.max(0, Math.floor(bytes));
    if (safeBytes === 0) {
      this._sharedBytes.delete(key);
    } else {
      this._sharedBytes.set(key, safeBytes);
    }
    this.enforceLimits();
  }

  getSharedTrackedBytes(): number {
    let total = 0;
    for (const b of this._sharedBytes.values()) total += b;
    return total;
  }

  getTotalTrackedBytes(): number {
    let total = this.getSharedTrackedBytes();
    for (const entry of this._scenes.values()) {
      if (entry._resident.isGpuResident()) {
        total += entry._resident.getTrackedGpuBytes();
      }
    }
    return total;
  }

  getHotSceneKeys(): string[] {
    const hot: string[] = [];
    for (const [key, entry] of this._scenes) {
      if (entry._resident.isGpuResident()) {
        hot.push(key);
      }
    }
    return hot;
  }

  isSceneResident(sceneKey: string): boolean {
    return this._scenes.get(sceneKey)?._resident.isGpuResident() ?? false;
  }

  getHotSceneCount(): number {
    let count = 0;
    for (const entry of this._scenes.values()) {
      if (entry._resident.isGpuResident()) {
        count += 1;
      }
    }
    return count;
  }

  getScene<T extends GpuResidentHandle = GpuResidentHandle>(sceneKey: string): T | null {
    return (this._scenes.get(sceneKey)?._resident as T | undefined) ?? null;
  }

  registerScene(resident: GpuResidentHandle, makeActive = true): void {
    const prev = this._scenes.get(resident.sceneKey);
    if (prev && prev._resident !== resident) {
      prev._resident.dispose();
    }
    this._scenes.set(resident.sceneKey, {
      _resident: resident,
      _lastUsedTick: this._tickCounter++,
    });
    if (makeActive) {
      this._activeSceneKey = resident.sceneKey;
    }
    this.enforceLimits();
  }

  /**
   * Activates a registered scene:
   * - If already hot-resident on GPU: touches LRU tick in O(1) (`< 16 ms`, zero VBO re-upload).
   * - If previously LRU-evicted: restores GPU VBOs/textures from retained `LOD0`/`Compact` payload (`< 150 ms`).
   */
  activateScene<T extends GpuResidentHandle = GpuResidentHandle>(sceneKey: string): T | null {
    const entry = this._scenes.get(sceneKey);
    if (!entry) return null;
    this._activeSceneKey = sceneKey;
    entry._lastUsedTick = this._tickCounter++;
    if (!entry._resident.isGpuResident()) {
      entry._resident.restoreGpuResources();
    }
    this.enforceLimits();
    return entry._resident as T;
  }

  notifySceneBytesChanged(sceneKey: string): void {
    const entry = this._scenes.get(sceneKey);
    if (entry) {
      entry._lastUsedTick = this._tickCounter++;
    }
    this.enforceLimits();
  }

  onSceneEvicted(listener: (sceneKey: string) => void): () => void {
    this._evictionListeners.add(listener);
    return () => {
      this._evictionListeners.delete(listener);
    };
  }

  evictScene(sceneKey: string): boolean {
    const entry = this._scenes.get(sceneKey);
    if (!entry || !entry._resident.isGpuResident()) return false;
    entry._resident.evictGpuResources();
    this._evictedCount += 1;
    for (const listener of this._evictionListeners) {
      listener(sceneKey);
    }
    return true;
  }

  /** Reference-counted pin so overlapping thumbnail and compare/overlay pins never drop each other. */
  pinScene(sceneKey: string): void {
    this._pinCounts.set(sceneKey, (this._pinCounts.get(sceneKey) ?? 0) + 1);
  }

  unpinScene(sceneKey: string): void {
    const cur = this._pinCounts.get(sceneKey) ?? 0;
    if (cur <= 1) {
      this._pinCounts.delete(sceneKey);
      this.enforceLimits();
    } else {
      this._pinCounts.set(sceneKey, cur - 1);
    }
  }

  isScenePinned(sceneKey: string): boolean {
    return (this._pinCounts.get(sceneKey) ?? 0) > 0;
  }

  getPinnedSceneKeys(): string[] {
    return Array.from(this._pinCounts.keys());
  }

  removeScene(sceneKey: string): void {
    const entry = this._scenes.get(sceneKey);
    this._pinCounts.delete(sceneKey);
    if (!entry) return;
    entry._resident.dispose();
    this._scenes.delete(sceneKey);
    if (this._activeSceneKey === sceneKey) {
      this._activeSceneKey = null;
    }
  }

  /** Evicts least-recently-used background scenes until both `maxHotScenes` and `budgetBytes` are satisfied. */
  enforceLimits(): void {
    while (
      this.getHotSceneCount() > this._maxHotScenes ||
      this.getTotalTrackedBytes() > this._budgetBytes
    ) {
      let candidateKey: string | null = null;
      let oldestTick = Number.POSITIVE_INFINITY;

      for (const [key, entry] of this._scenes) {
        if (key === this._activeSceneKey || this.isScenePinned(key)) continue;
        if (!entry._resident.isGpuResident()) continue;
        if (entry._lastUsedTick < oldestTick) {
          oldestTick = entry._lastUsedTick;
          candidateKey = key;
        }
      }

      if (!candidateKey) {
        // Never evict the currently foreground active or pinned scene.
        break;
      }
      this.evictScene(candidateKey);
    }
  }

  dispose(): void {
    for (const entry of this._scenes.values()) {
      entry._resident.dispose();
    }
    this._scenes.clear();
    this._sharedBytes.clear();
    this._pinCounts.clear();
    this._evictionListeners.clear();
    this._activeSceneKey = null;
  }
}
