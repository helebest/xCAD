import { validateAndIndexXcf } from './index.js';
import type { WorkerIndexRequest, WorkerIndexResponse } from './xcf-types.js';

interface DedicatedWorkerScopeLike {
  onmessage: ((ev: MessageEvent<WorkerIndexRequest>) => void) | null;
  postMessage(message: WorkerIndexResponse, transfer?: Transferable[]): void;
}

const workerScope = globalThis as unknown as DedicatedWorkerScopeLike;

workerScope.onmessage = async (event: MessageEvent<WorkerIndexRequest>) => {
  const req = event.data;
  if (!req || req.type !== 'index') {
    return;
  }

  try {
    const payload = await validateAndIndexXcf(req.buffer, {
      ...(req.chunkSize !== undefined ? { chunkSize: req.chunkSize } : {}),
    });
    const response: WorkerIndexResponse = {
      id: req.id,
      ok: true,
      payload,
    };
    // Transfer ONLY the JS-owned standalone ArrayBuffer zero-copy back to the main thread
    // (NEVER WebAssembly.Memory.buffer, which throws DataCloneError).
    workerScope.postMessage(response, [payload.buffer]);
  } catch (err) {
    const response: WorkerIndexResponse = {
      id: req.id,
      ok: false,
      error: err instanceof Error ? err.message : String(err),
    };
    workerScope.postMessage(response);
  }
};
