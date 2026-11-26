import { getCoreHandshake as getWasmCoreHandshake } from 'xcad-wasm-worker';

export const SDK_VERSION = '0.1.0';

export interface HealthStatus {
  status: string;
  engine: string;
  xcfVersion: number;
}

export interface XCadClientOptions {
  baseUrl?: string;
  fetchImpl?: typeof fetch;
}

/**
 * Framework-free embeddable viewer client for xCAD.
 */
export class XCadClient {
  private readonly baseUrl: string;
  private readonly fetchFn: typeof fetch;
  private disposed = false;

  constructor(options: XCadClientOptions = {}) {
    this.baseUrl = (options.baseUrl ?? 'http://127.0.0.1:8090').replace(/\/+$/, '');
    this.fetchFn = options.fetchImpl ?? globalThis.fetch.bind(globalThis);
  }

  private assertActive(): void {
    if (this.disposed) {
      throw new Error('XCadClient has been disposed');
    }
  }

  /**
   * Returns whether `dispose()` has been called on this client instance.
   */
  isDisposed(): boolean {
    return this.disposed;
  }

  /**
   * Initializes the shared `xcad-core` WASM module and returns its handshake token.
   */
  async getCoreHandshake(): Promise<string> {
    this.assertActive();
    return getWasmCoreHandshake();
  }

  /**
   * Queries `GET /api/v1/health` on the configured `xcad-server` endpoint.
   */
  async checkServerHealth(): Promise<HealthStatus> {
    this.assertActive();
    const response = await this.fetchFn(`${this.baseUrl}/api/v1/health`, {
      method: 'GET',
      headers: { Accept: 'application/json' },
    });

    if (!response.ok) {
      throw new Error(`Health check failed with HTTP ${response.status}`);
    }

    const data = (await response.json()) as Partial<HealthStatus>;
    if (
      typeof data.status !== 'string' ||
      typeof data.engine !== 'string' ||
      typeof data.xcfVersion !== 'number'
    ) {
      throw new Error('Invalid health check payload from xcad-server');
    }

    return {
      status: data.status,
      engine: data.engine,
      xcfVersion: data.xcfVersion,
    };
  }

  /**
   * Releases client resources and prevents subsequent operations.
   */
  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
  }
}

export { XCadClient as XCadViewerClient };
