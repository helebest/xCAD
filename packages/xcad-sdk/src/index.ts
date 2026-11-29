import { getCoreHandshake as getWasmCoreHandshake } from 'xcad-wasm-worker';
import type {
  DrawingDetailDto,
  DrawingSummaryDto,
  HealthStatus,
  XCadClientOptions,
} from './types.js';

export const SDK_VERSION = '0.1.0';

export * from './types.js';
export { CadCamera } from './camera.js';
export {
  ATLAS_SIZE,
  DEFAULT_GLYPH_FONT_FAMILY,
  GLYPH_PADDING_PX,
  GlyphAtlas,
  QUANTIZED_FONT_BUCKETS,
  SUBPIXEL_TEXT_CULL_PX,
  selectQuantizedFontBucket,
  type GlyphMetrics,
  type QuantizedFontBucket,
} from './glyph-atlas.js';
export { LAYER_UBO_BYTE_LENGTH, XCadWebGL2Renderer } from './renderer.js';
export { XCadViewer } from './viewer.js';

/**
 * Framework-free embeddable API client for `xcad-server`.
 */
export class XCadClient {
  private readonly baseUrl: string;
  private readonly fetchFn: typeof fetch;
  private readonly authToken: string | undefined;
  private disposed = false;

  constructor(options: XCadClientOptions = {}) {
    this.baseUrl = (options.baseUrl ?? 'http://127.0.0.1:8090').replace(/\/+$/, '');
    this.fetchFn = options.fetchImpl ?? globalThis.fetch.bind(globalThis);
    this.authToken = options.authToken;
  }

  private assertActive(): void {
    if (this.disposed) {
      throw new Error('XCadClient has been disposed');
    }
  }

  private buildHeaders(extra: Record<string, string> = {}, includeAuth = true): Record<string, string> {
    const headers: Record<string, string> = { ...extra };
    if (includeAuth && this.authToken) {
      headers['Authorization'] = `Bearer ${this.authToken}`;
    }
    return headers;
  }

  private resolveUrl(pathOrUrl: string): string {
    if (/^https?:\/\//i.test(pathOrUrl) || pathOrUrl.startsWith('//')) {
      return pathOrUrl;
    }
    return `${this.baseUrl}${pathOrUrl.startsWith('/') ? '' : '/'}${pathOrUrl}`;
  }

  /**
   * Returns true only when `targetUrl` resolves to the exact same origin as the configured
   * API base URL (prevents leaking `Authorization: Bearer` tokens to third-party origins).
   */
  private isSameApiOrigin(targetUrl: string): boolean {
    if (this.baseUrl === '') {
      if (targetUrl.startsWith('//') || /^[a-z][a-z0-9+.-]*:/i.test(targetUrl)) {
        if (typeof window !== 'undefined' && window.location?.origin) {
          try {
            return new URL(targetUrl, window.location.origin).origin === window.location.origin;
          } catch {
            return false;
          }
        }
        return false;
      }
      return true;
    }
    try {
      const baseOrigin = new URL(this.baseUrl).origin;
      const resolvedOrigin = new URL(targetUrl, this.baseUrl).origin;
      return resolvedOrigin === baseOrigin;
    } catch {
      return false;
    }
  }

  /** Returns whether `dispose()` / `destroy()` has been called on this client instance. */
  isDisposed(): boolean {
    return this.disposed;
  }

  /** Initializes the shared `xcad-core` WASM module and returns its handshake token. */
  async getCoreHandshake(): Promise<string> {
    this.assertActive();
    return getWasmCoreHandshake();
  }

  /** Queries `GET /api/v1/health` on the configured `xcad-server` endpoint. */
  async checkServerHealth(): Promise<HealthStatus> {
    this.assertActive();
    const response = await this.fetchFn(this.resolveUrl('/api/v1/health'), {
      method: 'GET',
      headers: this.buildHeaders({ Accept: 'application/json' }),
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

  /** Lists persisted drawings via `GET /api/v1/drawings`. */
  async listDrawings(): Promise<DrawingSummaryDto[]> {
    this.assertActive();
    const response = await this.fetchFn(this.resolveUrl('/api/v1/drawings'), {
      method: 'GET',
      headers: this.buildHeaders({ Accept: 'application/json' }),
    });
    if (!response.ok) {
      throw new Error(await readApiErrorMessage(response, 'Failed to list drawings'));
    }
    return (await response.json()) as DrawingSummaryDto[];
  }

  /** Fetches drawing metadata and layout directory via `GET /api/v1/drawings/{doc_id}`. */
  async getDrawing(docId: string): Promise<DrawingDetailDto> {
    this.assertActive();
    const response = await this.fetchFn(
      this.resolveUrl(`/api/v1/drawings/${encodeURIComponent(docId)}`),
      {
        method: 'GET',
        headers: this.buildHeaders({ Accept: 'application/json' }),
      },
    );
    if (!response.ok) {
      throw new Error(await readApiErrorMessage(response, 'Failed to fetch drawing'));
    }
    return (await response.json()) as DrawingDetailDto;
  }

  /** Uploads a `.dwg` or `.dxf` file via multipart `POST /api/v1/drawings`. */
  async uploadDrawing(file: Blob, filename?: string): Promise<DrawingDetailDto> {
    this.assertActive();
    const form = new FormData();
    const resolvedName =
      filename ?? (file instanceof File && file.name ? file.name : 'drawing.dxf');
    form.append('file', file, resolvedName);

    const response = await this.fetchFn(this.resolveUrl('/api/v1/drawings'), {
      method: 'POST',
      headers: this.buildHeaders({ Accept: 'application/json' }),
      body: form,
    });
    if (!response.ok) {
      throw new Error(await readApiErrorMessage(response, 'Failed to convert drawing'));
    }
    return (await response.json()) as DrawingDetailDto;
  }

  /**
   * Downloads a layout's binary `XCF v1` stream as a standalone JS `ArrayBuffer`.
   * Automatically polls/retries on HTTP `202 Accepted` (honoring `Retry-After` with bounded retries).
   */
  async fetchLayoutXcf(xcfUrl: string, maxRetries = 20): Promise<ArrayBuffer> {
    this.assertActive();
    const resolved = this.resolveUrl(xcfUrl);
    const sameOrigin = this.isSameApiOrigin(xcfUrl);
    const attempts = Math.max(1, maxRetries);

    for (let attempt = 0; attempt < attempts; attempt += 1) {
      this.assertActive();
      const response = await this.fetchFn(resolved, {
        method: 'GET',
        headers: this.buildHeaders({ Accept: 'application/octet-stream' }, sameOrigin),
      });
      if (response.status === 202) {
        if (attempt + 1 >= attempts) {
          throw new Error('Layout XCF conversion is still in progress (HTTP 202)');
        }
        const retryHeader = response.headers?.get?.('Retry-After') ?? null;
        const parsedSec = retryHeader !== null ? Number.parseFloat(retryHeader) : Number.NaN;
        const delayMs =
          Number.isFinite(parsedSec) && parsedSec >= 0
            ? Math.min(Math.round(parsedSec * 1000), 5000)
            : 250;
        if (delayMs > 0) {
          await new Promise<void>((resolve) => {
            setTimeout(resolve, delayMs);
          });
        }
        continue;
      }
      if (!response.ok) {
        throw new Error(await readApiErrorMessage(response, 'Failed to download XCF stream'));
      }
      return response.arrayBuffer();
    }
    throw new Error('Layout XCF conversion is still in progress (HTTP 202)');
  }

  /** Releases client resources and prevents subsequent operations. */
  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
  }

  /** Alias for `dispose()`. */
  destroy(): void {
    this.dispose();
  }
}

async function readApiErrorMessage(response: Response, fallback: string): Promise<string> {
  try {
    const body = (await response.json()) as { message?: string; error?: string };
    if (typeof body.message === 'string' && body.message.trim().length > 0) {
      return `${body.message} (HTTP ${response.status})`;
    }
  } catch {
    // Fallback to plain status text below.
  }
  return `${fallback} (HTTP ${response.status})`;
}

export { XCadClient as XCadViewerClient };
