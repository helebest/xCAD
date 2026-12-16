import { WorkerSceneRegistry, initCoreFromWasmModule, validateAndIndexXcf } from './index.js';
import type { WorkerRequest, WorkerResponse } from './xcf-types.js';

interface DedicatedWorkerScopeLike {
  onmessage: ((ev: MessageEvent<WorkerRequest>) => void) | null;
  postMessage(message: WorkerResponse, transfer?: Transferable[]): void;
}

const workerScope = globalThis as unknown as DedicatedWorkerScopeLike;
const registry = new WorkerSceneRegistry();

workerScope.onmessage = async (event: MessageEvent<WorkerRequest>) => {
  const req = event.data;
  if (!req || typeof req !== 'object' || typeof req.type !== 'string') {
    return;
  }

  try {
    if (req.type === 'initWasmModule') {
      await initCoreFromWasmModule(req.module);
      const response: WorkerResponse = {
        id: req.id,
        ok: true,
        kind: 'wasmInitialized',
      };
      workerScope.postMessage(response);
      return;
    }

    if (req.type === 'index') {
      const payload = await validateAndIndexXcf(req.buffer, {
        ...(req.chunkSize !== undefined ? { chunkSize: req.chunkSize } : {}),
      });
      const response: WorkerResponse = {
        id: req.id,
        ok: true,
        kind: 'index',
        payload,
      };
      const transfer: Transferable[] = [payload.buffer];
      if (payload.snapPackBuffer) {
        transfer.push(payload.snapPackBuffer);
      }
      // Transfer ONLY JS-owned standalone ArrayBuffers zero-copy back to the main thread
      // (NEVER WebAssembly.Memory.buffer, which throws DataCloneError).
      workerScope.postMessage(response, transfer);
      return;
    }

    if (req.type === 'mountScene') {
      const payload = await registry.mountScene(req.sceneKey, req.buffer, req.chunkSize, {
        ...(req.deferBackground ? { deferBackground: true } : {}),
      });
      const response: WorkerResponse = {
        id: req.id,
        ok: true,
        kind: 'index',
        payload,
      };
      const transfer: Transferable[] = [payload.buffer];
      if (payload.snapPackBuffer) {
        transfer.push(payload.snapPackBuffer);
      }
      workerScope.postMessage(response, transfer);
      return;
    }

    if (req.type === 'hydrateSceneBackground') {
      const result = await registry.hydrateSceneBackground(req.sceneKey);
      const response: WorkerResponse = {
        id: req.id,
        ok: true,
        kind: 'hydrateBackground',
        result,
      };
      const transfer: Transferable[] = [];
      if (result.snapPackBuffer) {
        transfer.push(result.snapPackBuffer);
      }
      workerScope.postMessage(response, transfer);
      return;
    }

    if (req.type === 'mountTile') {
      const payload = await registry.mountTile(
        req.sceneKey,
        req.tileId,
        req.buffer,
        req.expectedEtagXxh3,
        req.chunkSize,
      );
      const response: WorkerResponse = {
        id: req.id,
        ok: true,
        kind: 'index',
        payload,
      };
      const transfer: Transferable[] = [payload.buffer];
      if (payload.snapPackBuffer) {
        transfer.push(payload.snapPackBuffer);
      }
      workerScope.postMessage(response, transfer);
      return;
    }

    if (req.type === 'mountSearch') {
      const summary = await registry.mountSearchIndex(req.sceneKey, req.buffer, req.chunkSize);
      const response: WorkerResponse = {
        id: req.id,
        ok: true,
        kind: 'searchSummary',
        summary,
      };
      workerScope.postMessage(response);
      return;
    }

    if (req.type === 'searchText') {
      const matches = registry.searchText(req.sceneKey, req.query, req.options);
      const response: WorkerResponse = {
        id: req.id,
        ok: true,
        kind: 'searchMatches',
        matches,
      };
      workerScope.postMessage(response);
      return;
    }

    if (req.type === 'evictScene') {
      registry.evictScene(req.sceneKey);
      const response: WorkerResponse = {
        id: req.id,
        ok: true,
        kind: 'evicted',
      };
      workerScope.postMessage(response);
    }
  } catch (err) {
    const response: WorkerResponse = {
      id: req.id,
      ok: false,
      error: err instanceof Error ? err.message : String(err),
    };
    workerScope.postMessage(response);
  }
};
