import initWasm, { xcad_core_handshake } from '../pkg/xcad_core.js';

let initPromise: Promise<void> | null = null;

function isNodeRuntime(): boolean {
  return (
    typeof process !== 'undefined' &&
    typeof process.versions === 'object' &&
    process.versions !== null &&
    typeof process.versions.node === 'string'
  );
}

async function resolveNodeWasmBytes(wasmUrl: URL): Promise<Uint8Array> {
  const fsSpecifier = 'node:fs/promises';
  const fsSyncSpecifier = 'node:fs';
  const pathSpecifier = 'node:path';
  const urlSpecifier = 'node:url';

  const { readFile } = (await import(/* @vite-ignore */ fsSpecifier)) as typeof import('node:fs/promises');
  const { existsSync } = (await import(/* @vite-ignore */ fsSyncSpecifier)) as typeof import('node:fs');
  const pathMod = (await import(/* @vite-ignore */ pathSpecifier)) as typeof import('node:path');
  const { fileURLToPath } = (await import(/* @vite-ignore */ urlSpecifier)) as typeof import('node:url');

  const candidates: string[] = [];
  if (wasmUrl.protocol === 'file:') {
    candidates.push(fileURLToPath(wasmUrl));
  }
  if (wasmUrl.pathname.startsWith('/@fs/')) {
    let fsPath = decodeURIComponent(wasmUrl.pathname.slice('/@fs'.length));
    if (/^\/[A-Za-z]:\//.test(fsPath)) {
      fsPath = fsPath.slice(1);
    }
    candidates.push(fsPath);
  }
  if (typeof import.meta.dirname === 'string') {
    candidates.push(pathMod.resolve(import.meta.dirname, '../pkg/xcad_core_bg.wasm'));
  }
  candidates.push(
    pathMod.resolve(process.cwd(), 'packages/xcad-wasm-worker/pkg/xcad_core_bg.wasm'),
    pathMod.resolve(process.cwd(), '../xcad-wasm-worker/pkg/xcad_core_bg.wasm'),
  );

  for (const candidate of candidates) {
    if (existsSync(candidate)) {
      return readFile(candidate);
    }
  }
  throw new Error(`Unable to locate xcad_core_bg.wasm from ${wasmUrl.href}`);
}

/**
 * Initializes the compiled `xcad-core` WebAssembly module once across both
 * browser/Worker (`fetch` + URL) and Node.js (`fs/promises` readFile) runtimes.
 */
export async function ensureCoreInitialized(): Promise<void> {
  if (!initPromise) {
    initPromise = (async () => {
      const wasmUrl = new URL('../pkg/xcad_core_bg.wasm', import.meta.url);
      if (isNodeRuntime()) {
        const bytes = await resolveNodeWasmBytes(wasmUrl);
        await initWasm({ module_or_path: bytes });
      } else {
        await initWasm({ module_or_path: wasmUrl });
      }
    })();
  }
  return initPromise;
}

/**
 * Executes the real `xcad-core` WASM handshake and returns `"XCF1:v1"`.
 */
export async function getCoreHandshake(): Promise<string> {
  await ensureCoreInitialized();
  return xcad_core_handshake();
}
