import { getCoreHandshake as getWasmCoreHandshake } from 'xcad-wasm-worker';
import type {
  CompanionImageUpload,
  DrawingDetailDto,
  DrawingSummaryDto,
  HealthStatus,
  LayoutTilesManifestDto,
  XCadClientOptions,
} from './types.js';

export const SDK_VERSION = '0.1.0';

/**
 * Normalizes a CAD `IMAGEDEF` path or uploaded raster filename to its canonical match key:
 * splits on `/` and `\`, takes the last non-empty segment, applies Unicode NFC, and lowercases.
 * Mirrors `xcad_vectorizer::normalize_raster_basename` 1:1.
 */
export function normalizeRasterBasename(rawPath: string): string {
  const trimmed = rawPath.trim();
  if (!trimmed) return '';
  const segments = trimmed.split(/[/\\]/);
  let lastSeg = '';
  for (let i = segments.length - 1; i >= 0; i -= 1) {
    const seg = segments[i]!.trim();
    if (seg.length > 0) {
      lastSeg = seg;
      break;
    }
  }
  if (!lastSeg) return '';
  return lastSeg.normalize('NFC').toLowerCase();
}

const BACKOFF_202_MS = [150, 300, 600] as const;

function createAbortError(): Error {
  const err = new Error('The operation was aborted');
  err.name = 'AbortError';
  return err;
}

function abortableDelay(ms: number, signal?: AbortSignal): Promise<void> {
  if (signal?.aborted) {
    return Promise.reject(createAbortError());
  }
  if (ms <= 0) {
    return Promise.resolve();
  }
  return new Promise<void>((resolve, reject) => {
    const onAbort = () => {
      clearTimeout(timer);
      reject(createAbortError());
    };
    const timer = setTimeout(() => {
      signal?.removeEventListener('abort', onAbort);
      resolve();
    }, ms);
    signal?.addEventListener('abort', onAbort, { once: true });
  });
}

export * from './types.js';
export * from './measurement.js';
export * from './compare-overlay.js';
export { CadCamera } from './camera.js';
export {
  ATLAS_SIZE,
  DEFAULT_GLYPH_FONT_FAMILY,
  GLYPH_PADDING_PX,
  GlyphAtlas,
  INITIAL_ATLAS_LAYERS,
  MAX_ATLAS_LAYERS,
  QUANTIZED_FONT_BUCKETS,
  SUBPIXEL_TEXT_CULL_PX,
  selectQuantizedFontBucket,
  type GlyphMetrics,
  type QuantizedFontBucket,
} from './glyph-atlas.js';
export {
  DELTA_L_MIN,
  TEXT_VERTEX_STRIDE,
  packLayerAndAtlasPage,
} from './shaders.js';
export {
  SharedGpuContext,
  type CompareProgramBundle,
  type CompareTextureBundle,
  type HotspotFramebufferBundle,
  type ProgramInfo,
  type SharedGpuContextOptions,
} from './gpu-context.js';
export {
  DEFAULT_GPU_BUDGET_BYTES,
  DEFAULT_MAX_HOT_SCENES,
  GpuResourcePool,
  type GpuResidentHandle,
  type GpuResourcePoolOptions,
} from './resource-pool.js';
export {
  GlobalTileConcurrencyLimiter,
  MAX_GLOBAL_TILE_CONCURRENCY,
  MAX_TILE_CONCURRENCY,
  MultiSceneTileScheduler,
  TileStreamer,
  buildTileDescriptorsFromLod0,
  type MultiSceneSheetStreamTarget,
  type MultiSceneTileSchedulerOptions,
  type TileFetchClientLike,
  type TileStreamDescriptor,
  type TileStreamerOptions,
} from './tile-streamer.js';
export {
  DARK_BG_RGBA,
  GRAY_BG_RGBA,
  HAIRLINE_LWT_MAX_01MM,
  LAYER_UBO_BYTE_LENGTH,
  LIGHT_BG_RGBA,
  SceneGpuResident,
  XCadWebGL2Renderer,
  buildGlobalPass2KWayMerge,
  computeHairlineCutoff01mm,
  computeImageClipStencilFunc,
  resolveEffectiveImageHash,
  type Pass2Batch,
  type TileGpuSlot,
} from './renderer.js';
export { XCadViewer, type LoadSceneOptions } from './viewer.js';
export {
  SharedXcfWorkerBridge,
  makeSceneKey,
  type SearchIndexSummary,
  type TextSearchMatch,
  type TextSearchOptions,
  type XcfCharBox,
  type XcfImageMeta,
  type XcfTileMeta,
} from 'xcad-wasm-worker';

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
    return this.uploadDrawingWithAssets(file, filename);
  }

  /**
   * Uploads a primary `.dwg` / `.dxf` drawing alongside `0..64` companion raster images
   * in a single multipart `POST /api/v1/drawings` request.
   */
  async uploadDrawingWithAssets(
    cadFile: Blob,
    cadFilename?: string,
    companionImages?: readonly CompanionImageUpload[],
  ): Promise<DrawingDetailDto> {
    this.assertActive();
    const form = new FormData();
    const resolvedName =
      cadFilename ?? (cadFile instanceof File && cadFile.name ? cadFile.name : 'drawing.dxf');
    form.append('file', cadFile, resolvedName);
    if (companionImages && companionImages.length > 0) {
      for (const img of companionImages) {
        form.append('images', img.file, img.filename);
      }
    }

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
   * Stage-2 companion raster image upload via `POST /api/v1/drawings/{doc_id}/images`.
   * Returns updated `DrawingDetailDto` (`missingImages`, `rasterBindings`) without re-encoding XCF.
   */
  async uploadCompanionImages(
    docId: string,
    images: readonly CompanionImageUpload[],
  ): Promise<DrawingDetailDto> {
    this.assertActive();
    const form = new FormData();
    for (const img of images) {
      form.append('images', img.file, img.filename);
    }
    const response = await this.fetchFn(
      this.resolveUrl(`/api/v1/drawings/${encodeURIComponent(docId)}/images`),
      {
        method: 'POST',
        headers: this.buildHeaders({ Accept: 'application/json' }),
        body: form,
      },
    );
    if (!response.ok) {
      throw new Error(await readApiErrorMessage(response, 'Failed to upload companion images'));
    }
    return (await response.json()) as DrawingDetailDto;
  }

  /** Fetches the progressive tile and search manifest for a layout via `GET .../tiles`. */
  async getLayoutTiles(
    docId: string,
    layoutId: string,
    signal?: AbortSignal,
  ): Promise<LayoutTilesManifestDto> {
    this.assertActive();
    if (signal?.aborted) throw createAbortError();
    const response = await this.fetchFn(
      this.resolveUrl(
        `/api/v1/drawings/${encodeURIComponent(docId)}/layouts/${encodeURIComponent(layoutId)}/tiles`,
      ),
      {
        method: 'GET',
        headers: this.buildHeaders({ Accept: 'application/json' }),
        ...(signal ? { signal } : {}),
      },
    );
    if (!response.ok) {
      throw new Error(await readApiErrorMessage(response, 'Failed to fetch layout tiles manifest'));
    }
    return (await response.json()) as LayoutTilesManifestDto;
  }

  private async fetchXcfBinaryWith202Backoff(
    url: string,
    label: string,
    signal?: AbortSignal,
    maxRetries = 20,
    useProgressiveBackoff = false,
  ): Promise<ArrayBuffer> {
    this.assertActive();
    if (signal?.aborted) throw createAbortError();
    const resolved = this.resolveUrl(url);
    const sameOrigin = this.isSameApiOrigin(url);
    const attempts = Math.max(1, maxRetries);

    for (let attempt = 0; attempt < attempts; attempt += 1) {
      this.assertActive();
      if (signal?.aborted) throw createAbortError();
      const response = await this.fetchFn(resolved, {
        method: 'GET',
        headers: this.buildHeaders({ Accept: 'application/octet-stream' }, sameOrigin),
        ...(signal ? { signal } : {}),
      });
      if (response.status === 202) {
        if (attempt + 1 >= attempts) {
          throw new Error(`${label} is still in progress (HTTP 202)`);
        }
        const retryHeader = response.headers?.get?.('Retry-After') ?? null;
        const parsedSec = retryHeader !== null ? Number.parseFloat(retryHeader) : Number.NaN;
        let delayMs: number;
        if (Number.isFinite(parsedSec) && parsedSec >= 0) {
          delayMs = Math.min(Math.round(parsedSec * 1000), 5000);
        } else if (useProgressiveBackoff) {
          const backoffIdx = Math.min(attempt, BACKOFF_202_MS.length - 1);
          delayMs = BACKOFF_202_MS[backoffIdx]!;
        } else {
          delayMs = 250;
        }
        await abortableDelay(delayMs, signal);
        continue;
      }
      if (!response.ok) {
        throw new Error(await readApiErrorMessage(response, `Failed to download ${label}`));
      }
      return response.arrayBuffer();
    }
    throw new Error(`${label} is still in progress (HTTP 202)`);
  }

  /**
   * Downloads a layout's binary `XCF v1` stream as a standalone JS `ArrayBuffer`.
   * Automatically polls/retries on HTTP `202 Accepted` (honoring `Retry-After` with bounded retries).
   */
  async fetchLayoutXcf(
    xcfUrl: string,
    maxRetries = 20,
    signal?: AbortSignal,
  ): Promise<ArrayBuffer> {
    return this.fetchXcfBinaryWith202Backoff(
      xcfUrl,
      'Layout XCF conversion',
      signal,
      maxRetries,
      false,
    );
  }

  /**
   * Downloads a progressive tile `XCF v1` stream with abortable `150ms -> 300ms -> 600ms`
   * HTTP `202 Accepted` backoff and same-origin `Authorization: Bearer` preservation.
   */
  async fetchTileXcf(tileUrl: string, signal?: AbortSignal): Promise<ArrayBuffer> {
    return this.fetchXcfBinaryWith202Backoff(tileUrl, 'Tile XCF stream', signal, 20, true);
  }

  /**
   * Downloads a layout's `search.xcf` (`SearchIndex`) stream with abortable `202 Accepted`
   * backoff and same-origin `Authorization: Bearer` preservation.
   */
  async fetchSearchXcf(searchUrl: string, signal?: AbortSignal): Promise<ArrayBuffer> {
    return this.fetchXcfBinaryWith202Backoff(searchUrl, 'Search index XCF stream', signal, 20, true);
  }

  /**
   * Downloads an authorized raster asset `Blob` via `GET /api/v1/drawings/{doc_id}/images/{asset_hash}`,
   * preserving `Authorization: Bearer` so `createImageBitmap(blob)` works under Bearer auth.
   */
  async fetchRasterImageBlob(
    docId: string,
    assetHashHex: string,
    signal?: AbortSignal,
  ): Promise<Blob> {
    this.assertActive();
    if (signal?.aborted) throw createAbortError();
    const response = await this.fetchFn(
      this.resolveUrl(
        `/api/v1/drawings/${encodeURIComponent(docId)}/images/${encodeURIComponent(assetHashHex)}`,
      ),
      {
        method: 'GET',
        headers: this.buildHeaders({ Accept: 'image/*' }),
        ...(signal ? { signal } : {}),
      },
    );
    if (!response.ok) {
      throw new Error(await readApiErrorMessage(response, 'Failed to fetch raster image asset'));
    }
    return response.blob();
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
