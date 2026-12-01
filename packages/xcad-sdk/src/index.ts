import { getCoreHandshake as getWasmCoreHandshake } from 'xcad-wasm-worker';
import type {
  CompanionImageUpload,
  DrawingDetailDto,
  DrawingSummaryDto,
  HealthStatus,
  LayoutTilesManifestDto,
  XCadClientOptions,
} from './types.js';
import { DEFAULT_MARKUP_STYLE } from './markup/types.js';
import type {
  AnnotationDriftDiagnostic,
  AnnotationItem,
  AnnotationReplyItem,
  BookmarkItem,
  CreateAnnotationPayload,
  CreateBookmarkPayload,
  DriftState,
  MarkupAnchor,
  MarkupKind,
  MarkupStatus,
  MarkupStyle,
  PatchAnnotationPayload,
  ReviewerRole,
  SessionInfoDto,
} from './markup/types.js';
import { ZERO_HANDLE_HEX } from './markup/ent0-table.js';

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
export * from './markup/types.js';
export * from './markup/ent0-table.js';
export * from './markup/manager.js';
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
  private userSub: string | undefined;
  private userName: string | undefined;
  private userRole: ReviewerRole | undefined;
  private disposed = false;

  constructor(options: XCadClientOptions = {}) {
    this.baseUrl = (options.baseUrl ?? 'http://127.0.0.1:8090').replace(/\/+$/, '');
    this.fetchFn = options.fetchImpl ?? globalThis.fetch.bind(globalThis);
    this.authToken = options.authToken;
    this.userSub = options.userSub;
    this.userName = options.userName;
    this.userRole = options.userRole;
  }

  /** Updates Open-mode reviewer identity headers (`X-XCad-User-*`, RFC 3986 encoded). */
  setUserIdentity(identity: { userSub?: string; userName?: string; userRole?: ReviewerRole }): void {
    this.assertActive();
    if (identity.userSub !== undefined) this.userSub = identity.userSub;
    if (identity.userName !== undefined) this.userName = identity.userName;
    if (identity.userRole !== undefined) this.userRole = identity.userRole;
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
    if (includeAuth) {
      if (this.userSub) {
        headers['X-XCad-User-Sub'] = this.userSub;
      }
      if (this.userName) {
        headers['X-XCad-User-Name'] = encodeURIComponent(this.userName);
      }
      if (this.userRole) {
        headers['X-XCad-User-Role'] = this.userRole;
      }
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

  /** Queries `GET /api/v1/session` for active auth mode, reviewer role, and watermark policy. */
  async getSession(): Promise<SessionInfoDto> {
    this.assertActive();
    const response = await this.fetchFn(this.resolveUrl('/api/v1/session'), {
      method: 'GET',
      headers: this.buildHeaders({ Accept: 'application/json' }),
    });
    if (!response.ok) {
      throw new Error(await readApiErrorMessage(response, 'Failed to fetch session info'));
    }
    const raw = (await response.json()) as {
      authMode?: string;
      user?: { sub?: string; displayName?: string; role?: ReviewerRole };
      userSub?: string;
      userName?: string;
      userRole?: ReviewerRole;
      watermarkEnforced?: boolean;
      embedAllowedOrigins?: string[];
    };
    const out: SessionInfoDto = {
      authMode: raw.authMode ?? 'open',
      userSub: raw.user?.sub ?? raw.userSub ?? 'local-reviewer',
      userName: raw.user?.displayName ?? raw.userName ?? '审图员',
      userRole: raw.user?.role ?? raw.userRole ?? 'reviewer',
      watermarkEnforced: Boolean(raw.watermarkEnforced),
    };
    if (raw.embedAllowedOrigins) {
      out.embedAllowedOrigins = raw.embedAllowedOrigins;
    }
    return out;
  }

  /** Lists active annotations for a document layout via `GET /api/v1/drawings/{doc_id}/annotations`. */
  async listAnnotations(
    docId: string,
    options: { layoutName?: string; layoutId?: string; targetRevId?: string } = {},
  ): Promise<AnnotationItem[]> {
    this.assertActive();
    const qs = new URLSearchParams();
    if (options.layoutName) qs.set('layoutName', options.layoutName);
    if (options.layoutId) qs.set('layoutId', options.layoutId);
    if (options.targetRevId) qs.set('targetRevId', options.targetRevId);
    const suffix = qs.size > 0 ? `?${qs.toString()}` : '';
    const response = await this.fetchFn(
      this.resolveUrl(`/api/v1/drawings/${encodeURIComponent(docId)}/annotations${suffix}`),
      {
        method: 'GET',
        headers: this.buildHeaders({ Accept: 'application/json' }),
      },
    );
    if (!response.ok) {
      throw new Error(await readApiErrorMessage(response, 'Failed to list annotations'));
    }
    const payload = (await response.json()) as unknown[] | { items?: unknown[] };
    const list = Array.isArray(payload) ? payload : (payload.items ?? []);
    return list.map(deserializeAnnotationDto);
  }

  /** Creates a parametric markup annotation via `POST /api/v1/drawings/{doc_id}/annotations`. */
  async createAnnotation(docId: string, payload: CreateAnnotationPayload): Promise<AnnotationItem> {
    this.assertActive();
    const wireBody: Record<string, unknown> = {
      layoutName: payload.layoutName,
      kind: payload.kind,
      anchorMode: payload.anchor.mode,
      entityHandleHex: payload.anchor.entityHandleHex,
      viewportId: payload.anchor.viewportId,
      entityGeomHash32: payload.anchor.entityGeomHash32,
      entityBboxWcs: payload.anchor.entityBboxWcs,
      anchorWcs: payload.anchor.anchorWcs,
      geometry: payload.geometry,
      style: payload.style,
      contentText: payload.contentText ?? '',
      severity: payload.severity ?? 'minor',
      assignee: payload.assignee ?? '',
    };
    if (payload.revId) wireBody['revId'] = payload.revId;
    if (payload.layoutId) wireBody['layoutId'] = payload.layoutId;
    const response = await this.fetchFn(
      this.resolveUrl(`/api/v1/drawings/${encodeURIComponent(docId)}/annotations`),
      {
        method: 'POST',
        headers: this.buildHeaders({
          Accept: 'application/json',
          'Content-Type': 'application/json',
        }),
        body: JSON.stringify(wireBody),
      },
    );
    if (!response.ok) {
      throw new Error(await readApiErrorMessage(response, 'Failed to create annotation'));
    }
    return deserializeAnnotationDto(await response.json());
  }

  /** Patches an annotation with optimistic `baseRev` field-group merge via `PATCH .../annotations/{id}`. */
  async patchAnnotation(
    docId: string,
    annotationId: string,
    payload: PatchAnnotationPayload,
  ): Promise<AnnotationItem> {
    this.assertActive();
    const wirePatch: Record<string, unknown> = {};
    if (payload.patch.geometry !== undefined) wirePatch['geometry'] = payload.patch.geometry;
    if (payload.patch.anchor !== undefined) {
      wirePatch['anchor'] = payload.patch.anchor.anchorWcs;
      if (payload.patch.anchor.entityBboxWcs !== undefined) {
        wirePatch['entityBboxWcs'] = payload.patch.anchor.entityBboxWcs;
      }
    }
    if (payload.patch.style !== undefined) wirePatch['style'] = payload.patch.style;
    if (payload.patch.contentText !== undefined) wirePatch['contentText'] = payload.patch.contentText;
    if (payload.patch.status !== undefined) wirePatch['status'] = payload.patch.status;
    if (payload.patch.severity !== undefined) wirePatch['severity'] = payload.patch.severity;
    if (payload.patch.assignee !== undefined) wirePatch['assignee'] = payload.patch.assignee;
    if (payload.patch.snapshotHashHex !== undefined) {
      wirePatch['snapshotHashHex'] = payload.patch.snapshotHashHex;
    }
    const response = await this.fetchFn(
      this.resolveUrl(
        `/api/v1/drawings/${encodeURIComponent(docId)}/annotations/${encodeURIComponent(annotationId)}`,
      ),
      {
        method: 'PATCH',
        headers: this.buildHeaders({
          Accept: 'application/json',
          'Content-Type': 'application/json',
        }),
        body: JSON.stringify({ baseRev: payload.baseRev, patch: wirePatch }),
      },
    );
    if (!response.ok) {
      throw new Error(await readApiErrorMessage(response, 'Failed to patch annotation'));
    }
    return deserializeAnnotationDto(await response.json());
  }

  /** Soft-deletes a single annotation (`A-08`) via `DELETE .../annotations/{id}`. */
  async deleteAnnotation(docId: string, annotationId: string): Promise<void> {
    this.assertActive();
    const response = await this.fetchFn(
      this.resolveUrl(
        `/api/v1/drawings/${encodeURIComponent(docId)}/annotations/${encodeURIComponent(annotationId)}`,
      ),
      {
        method: 'DELETE',
        headers: this.buildHeaders({ Accept: 'application/json' }),
      },
    );
    if (!response.ok) {
      throw new Error(await readApiErrorMessage(response, 'Failed to delete annotation'));
    }
  }

  /**
   * Bulk soft-deletes all annotations in `layoutName` (`A-09`), sending the mandatory
   * `X-XCad-Confirm-Clear: true` header.
   */
  async clearAnnotations(
    docId: string,
    layoutName: string,
  ): Promise<{ deletedCount: number; clearedCount: number }> {
    this.assertActive();
    const qs = new URLSearchParams({ layoutName });
    const response = await this.fetchFn(
      this.resolveUrl(`/api/v1/drawings/${encodeURIComponent(docId)}/annotations?${qs.toString()}`),
      {
        method: 'DELETE',
        headers: this.buildHeaders({
          Accept: 'application/json',
          'X-XCad-Confirm-Clear': 'true',
        }),
      },
    );
    if (!response.ok) {
      throw new Error(await readApiErrorMessage(response, 'Failed to clear annotations'));
    }
    try {
      const data = (await response.json()) as { deletedCount?: number; clearedCount?: number };
      const count = data.deletedCount ?? data.clearedCount ?? 0;
      return { deletedCount: count, clearedCount: count };
    } catch {
      return { deletedCount: 0, clearedCount: 0 };
    }
  }

  /** Lists viewport bookmarks (`A-13`) via `GET /api/v1/drawings/{doc_id}/bookmarks`. */
  async listBookmarks(docId: string, layoutName?: string): Promise<BookmarkItem[]> {
    this.assertActive();
    const suffix = layoutName ? `?layoutName=${encodeURIComponent(layoutName)}` : '';
    const response = await this.fetchFn(
      this.resolveUrl(`/api/v1/drawings/${encodeURIComponent(docId)}/bookmarks${suffix}`),
      {
        method: 'GET',
        headers: this.buildHeaders({ Accept: 'application/json' }),
      },
    );
    if (!response.ok) {
      throw new Error(await readApiErrorMessage(response, 'Failed to list bookmarks'));
    }
    const payload = (await response.json()) as BookmarkItem[] | { items?: BookmarkItem[] };
    return Array.isArray(payload) ? payload : (payload.items ?? []);
  }

  /** Creates a viewport bookmark (`A-13`) via `POST /api/v1/drawings/{doc_id}/bookmarks`. */
  async createBookmark(docId: string, payload: CreateBookmarkPayload): Promise<BookmarkItem> {
    this.assertActive();
    const response = await this.fetchFn(
      this.resolveUrl(`/api/v1/drawings/${encodeURIComponent(docId)}/bookmarks`),
      {
        method: 'POST',
        headers: this.buildHeaders({
          Accept: 'application/json',
          'Content-Type': 'application/json',
        }),
        body: JSON.stringify(payload),
      },
    );
    if (!response.ok) {
      throw new Error(await readApiErrorMessage(response, 'Failed to create bookmark'));
    }
    return (await response.json()) as BookmarkItem;
  }

  /** Renames a viewport bookmark via `PATCH /api/v1/drawings/{doc_id}/bookmarks/{bookmark_id}`. */
  async renameBookmark(docId: string, bookmarkId: string, title: string): Promise<BookmarkItem> {
    this.assertActive();
    const response = await this.fetchFn(
      this.resolveUrl(
        `/api/v1/drawings/${encodeURIComponent(docId)}/bookmarks/${encodeURIComponent(bookmarkId)}`,
      ),
      {
        method: 'PATCH',
        headers: this.buildHeaders({
          Accept: 'application/json',
          'Content-Type': 'application/json',
        }),
        body: JSON.stringify({ title }),
      },
    );
    if (!response.ok) {
      throw new Error(await readApiErrorMessage(response, 'Failed to rename bookmark'));
    }
    return (await response.json()) as BookmarkItem;
  }

  /** Deletes a viewport bookmark via `DELETE /api/v1/drawings/{doc_id}/bookmarks/{bookmark_id}`. */
  async deleteBookmark(docId: string, bookmarkId: string): Promise<void> {
    this.assertActive();
    const response = await this.fetchFn(
      this.resolveUrl(
        `/api/v1/drawings/${encodeURIComponent(docId)}/bookmarks/${encodeURIComponent(bookmarkId)}`,
      ),
      {
        method: 'DELETE',
        headers: this.buildHeaders({ Accept: 'application/json' }),
      },
    );
    if (!response.ok) {
      throw new Error(await readApiErrorMessage(response, 'Failed to delete bookmark'));
    }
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

function deserializeAnnotationDto(raw: unknown): AnnotationItem {
  const r = (raw && typeof raw === 'object' ? raw : {}) as Record<string, unknown>;
  const existingAnchor =
    r['anchor'] && typeof r['anchor'] === 'object'
      ? (r['anchor'] as Partial<MarkupAnchor>)
      : null;
  const anchorWcsRaw = Array.isArray(r['anchorWcs']) ? (r['anchorWcs'] as number[]) : null;
  const entityBboxRaw = Array.isArray(r['entityBboxWcs'])
    ? (r['entityBboxWcs'] as number[])
    : null;
  const anchor: MarkupAnchor = existingAnchor
    ? {
        mode: existingAnchor.mode === 'entity' ? 'entity' : 'manual_wcs',
        entityHandleHex: existingAnchor.entityHandleHex ?? ZERO_HANDLE_HEX,
        viewportId: Number(existingAnchor.viewportId ?? 0),
        entityGeomHash32: Number(existingAnchor.entityGeomHash32 ?? 0),
        entityBboxWcs: existingAnchor.entityBboxWcs ?? null,
        anchorWcs: existingAnchor.anchorWcs ?? [0, 0],
      }
    : {
        mode: r['anchorMode'] === 'entity' ? 'entity' : 'manual_wcs',
        entityHandleHex:
          typeof r['entityHandleHex'] === 'string' ? r['entityHandleHex'] : ZERO_HANDLE_HEX,
        viewportId: Number(r['viewportId'] ?? 0),
        entityGeomHash32: Number(r['entityGeomHash32'] ?? 0),
        entityBboxWcs:
          entityBboxRaw && entityBboxRaw.length >= 4
            ? [
                Number(entityBboxRaw[0]),
                Number(entityBboxRaw[1]),
                Number(entityBboxRaw[2]),
                Number(entityBboxRaw[3]),
              ]
            : null,
        anchorWcs:
          anchorWcsRaw && anchorWcsRaw.length >= 2
            ? [Number(anchorWcsRaw[0]), Number(anchorWcsRaw[1])]
            : [0, 0],
      };

  const geomObj =
    r['geometry'] && typeof r['geometry'] === 'object'
      ? (r['geometry'] as { params?: unknown })
      : null;
  const params = Array.isArray(geomObj?.params) ? geomObj.params.map(Number) : [];
  const styleRaw =
    r['style'] && typeof r['style'] === 'object' ? (r['style'] as Partial<MarkupStyle>) : {};
  const style: MarkupStyle = { ...DEFAULT_MARKUP_STYLE, ...styleRaw };

  const out: AnnotationItem = {
    annotationId: String(r['annotationId'] ?? ''),
    docId: String(r['docId'] ?? ''),
    createdRevId: String(r['createdRevId'] ?? ''),
    anchoredRevId: String(r['anchoredRevId'] ?? r['createdRevId'] ?? ''),
    layoutName: String(r['layoutName'] ?? 'Model'),
    kind: (typeof r['kind'] === 'string' ? r['kind'] : 'rect') as MarkupKind,
    anchor,
    geometry: { params },
    style,
    contentText: String(r['contentText'] ?? ''),
    status: (typeof r['status'] === 'string' ? r['status'] : 'open') as MarkupStatus,
    severity: (typeof r['severity'] === 'string'
      ? r['severity']
      : 'minor') as AnnotationItem['severity'],
    assignee: String(r['assignee'] ?? ''),
    authorSub: String(r['authorSub'] ?? ''),
    authorName: String(r['authorName'] ?? ''),
    authorRole: (typeof r['authorRole'] === 'string'
      ? r['authorRole']
      : 'reviewer') as ReviewerRole,
    snapshotHashHex: typeof r['snapshotHashHex'] === 'string' ? r['snapshotHashHex'] : null,
    itemRev: Number(r['itemRev'] ?? 1),
    createdAtMs: Number(r['createdAtMs'] ?? 0),
    updatedAtMs: Number(r['updatedAtMs'] ?? 0),
  };

  if (Array.isArray(r['replies'])) {
    out.replies = (r['replies'] as Array<Record<string, unknown>>).map(
      (rep): AnnotationReplyItem => ({
        replyId: String(rep['replyId'] ?? ''),
        annotationId: String(rep['annotationId'] ?? out.annotationId),
        authorSub: String(rep['authorSub'] ?? ''),
        authorName: String(rep['authorName'] ?? ''),
        authorRole: (typeof rep['authorRole'] === 'string'
          ? rep['authorRole']
          : 'reviewer') as ReviewerRole,
        body: String(rep['body'] ?? ''),
        statusTransition:
          typeof rep['statusTransition'] === 'string'
            ? (rep['statusTransition'] as MarkupStatus)
            : null,
        createdAtMs: Number(rep['createdAtMs'] ?? 0),
      }),
    );
  }

  if (r['drift'] && typeof r['drift'] === 'object') {
    const d = r['drift'] as Record<string, unknown>;
    const deltaRaw = Array.isArray(d['suggestedDeltaWcs'])
      ? (d['suggestedDeltaWcs'] as number[])
      : null;
    const bboxRaw = Array.isArray(d['currentBboxWcs'])
      ? (d['currentBboxWcs'] as number[])
      : null;
    const drift: AnnotationDriftDiagnostic = {
      state: (typeof d['state'] === 'string' ? d['state'] : 'manual_wcs') as DriftState,
      targetRevId: String(d['targetRevId'] ?? ''),
      driftPending: Boolean(d['driftPending']),
    };
    if (deltaRaw && deltaRaw.length >= 2) {
      drift.suggestedDeltaWcs = [Number(deltaRaw[0]), Number(deltaRaw[1])];
    }
    if (bboxRaw && bboxRaw.length >= 4) {
      drift.currentBboxWcs = [
        Number(bboxRaw[0]),
        Number(bboxRaw[1]),
        Number(bboxRaw[2]),
        Number(bboxRaw[3]),
      ];
    }
    if (typeof d['currentGeomHash32'] === 'number') {
      drift.currentGeomHash32 = d['currentGeomHash32'];
    }
    out.drift = drift;
  }

  return out;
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
