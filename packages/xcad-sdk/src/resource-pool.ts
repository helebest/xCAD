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
  resident: GpuResidentHandle;
  lastUsedTick: number;
}

/**
 * Tracks exact TypeScript GPU byte allocations across `SharedGpuContext` (atlas/FBOs)
 * and all open `SceneGpuResident` instances (`gl.bufferData` + `gl.texImage2D/3D`),
 * enforcing `budgetBytes` (default `512 MiB`) and `maxHotScenes` (default `6`) via
 * LRU eviction of background scenes while keeping active tab switching `< 16 ms`.
 */
export class GpuResourcePool {
  private readonly budgetBytes: number;
  private readonly maxHotScenes: number;
  private readonly sharedBytes = new Map<string, number>();
  private readonly scenes = new Map<string, PoolEntry>();
  private readonly pinCounts = new Map<string, number>();
  private readonly evictionListeners = new Set<(sceneKey: string) => void>();
  private activeSceneKey: string | null = null;
  private tickCounter = 1;
  private evictedCount = 0;

  constructor(options: GpuResourcePoolOptions = {}) {
    this.budgetBytes = Math.max(1, options.budgetBytes ?? DEFAULT_GPU_BUDGET_BYTES);
    this.maxHotScenes = Math.max(1, options.maxHotScenes ?? DEFAULT_MAX_HOT_SCENES);
  }

  getBudgetBytes(): number {
    return this.budgetBytes;
  }

  getMaxHotScenes(): number {
    return this.maxHotScenes;
  }

  getActiveSceneKey(): string | null {
    return this.activeSceneKey;
  }

  getEvictionCount(): number {
    return this.evictedCount;
  }

  trackSharedBytes(key: string, bytes: number): void {
    const safeBytes = Math.max(0, Math.floor(bytes));
    if (safeBytes === 0) {
      this.sharedBytes.delete(key);
    } else {
      this.sharedBytes.set(key, safeBytes);
    }
    this.enforceLimits();
  }

  getSharedTrackedBytes(): number {
    let total = 0;
    for (const b of this.sharedBytes.values()) total += b;
    return total;
  }

  getTotalTrackedBytes(): number {
    let total = this.getSharedTrackedBytes();
    for (const entry of this.scenes.values()) {
      if (entry.resident.isGpuResident()) {
        total += entry.resident.getTrackedGpuBytes();
      }
    }
    return total;
  }

  getHotSceneKeys(): string[] {
    const hot: string[] = [];
    for (const [key, entry] of this.scenes) {
      if (entry.resident.isGpuResident()) {
        hot.push(key);
      }
    }
    return hot;
  }

  isSceneResident(sceneKey: string): boolean {
    return this.scenes.get(sceneKey)?.resident.isGpuResident() ?? false;
  }

  getHotSceneCount(): number {
    let count = 0;
    for (const entry of this.scenes.values()) {
      if (entry.resident.isGpuResident()) {
        count += 1;
      }
    }
    return count;
  }

  getScene<T extends GpuResidentHandle = GpuResidentHandle>(sceneKey: string): T | null {
    return (this.scenes.get(sceneKey)?.resident as T | undefined) ?? null;
  }

  registerScene(resident: GpuResidentHandle, makeActive = true): void {
    const prev = this.scenes.get(resident.sceneKey);
    if (prev && prev.resident !== resident) {
      prev.resident.dispose();
    }
    this.scenes.set(resident.sceneKey, {
      resident,
      lastUsedTick: this.tickCounter++,
    });
    if (makeActive) {
      this.activeSceneKey = resident.sceneKey;
    }
    this.enforceLimits();
  }

  /**
   * Activates a registered scene:
   * - If already hot-resident on GPU: touches LRU tick in O(1) (`< 16 ms`, zero VBO re-upload).
   * - If previously LRU-evicted: restores GPU VBOs/textures from retained `LOD0`/`Compact` payload (`< 150 ms`).
   */
  activateScene<T extends GpuResidentHandle = GpuResidentHandle>(sceneKey: string): T | null {
    const entry = this.scenes.get(sceneKey);
    if (!entry) return null;
    this.activeSceneKey = sceneKey;
    entry.lastUsedTick = this.tickCounter++;
    if (!entry.resident.isGpuResident()) {
      entry.resident.restoreGpuResources();
    }
    this.enforceLimits();
    return entry.resident as T;
  }

  notifySceneBytesChanged(sceneKey: string): void {
    const entry = this.scenes.get(sceneKey);
    if (entry) {
      entry.lastUsedTick = this.tickCounter++;
    }
    this.enforceLimits();
  }

  onSceneEvicted(listener: (sceneKey: string) => void): () => void {
    this.evictionListeners.add(listener);
    return () => {
      this.evictionListeners.delete(listener);
    };
  }

  evictScene(sceneKey: string): boolean {
    const entry = this.scenes.get(sceneKey);
    if (!entry || !entry.resident.isGpuResident()) return false;
    entry.resident.evictGpuResources();
    this.evictedCount += 1;
    for (const listener of this.evictionListeners) {
      listener(sceneKey);
    }
    return true;
  }

  /** Reference-counted pin so overlapping thumbnail and compare/overlay pins never drop each other. */
  pinScene(sceneKey: string): void {
    this.pinCounts.set(sceneKey, (this.pinCounts.get(sceneKey) ?? 0) + 1);
  }

  unpinScene(sceneKey: string): void {
    const cur = this.pinCounts.get(sceneKey) ?? 0;
    if (cur <= 1) {
      this.pinCounts.delete(sceneKey);
      this.enforceLimits();
    } else {
      this.pinCounts.set(sceneKey, cur - 1);
    }
  }

  isScenePinned(sceneKey: string): boolean {
    return (this.pinCounts.get(sceneKey) ?? 0) > 0;
  }

  getPinnedSceneKeys(): string[] {
    return Array.from(this.pinCounts.keys());
  }

  removeScene(sceneKey: string): void {
    const entry = this.scenes.get(sceneKey);
    this.pinCounts.delete(sceneKey);
    if (!entry) return;
    entry.resident.dispose();
    this.scenes.delete(sceneKey);
    if (this.activeSceneKey === sceneKey) {
      this.activeSceneKey = null;
    }
  }

  /** Evicts least-recently-used background scenes until both `maxHotScenes` and `budgetBytes` are satisfied. */
  enforceLimits(): void {
    while (
      this.getHotSceneCount() > this.maxHotScenes ||
      this.getTotalTrackedBytes() > this.budgetBytes
    ) {
      let candidateKey: string | null = null;
      let oldestTick = Number.POSITIVE_INFINITY;

      for (const [key, entry] of this.scenes) {
        if (key === this.activeSceneKey || this.isScenePinned(key)) continue;
        if (!entry.resident.isGpuResident()) continue;
        if (entry.lastUsedTick < oldestTick) {
          oldestTick = entry.lastUsedTick;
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
    for (const entry of this.scenes.values()) {
      entry.resident.dispose();
    }
    this.scenes.clear();
    this.sharedBytes.clear();
    this.pinCounts.clear();
    this.evictionListeners.clear();
    this.activeSceneKey = null;
  }
}
