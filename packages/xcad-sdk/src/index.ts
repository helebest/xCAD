import { getCoreHandshake as getWasmCoreHandshake } from 'xcad-wasm-worker';
import type {
  CompanionImageUpload,
  DrawingDetailDto,
  DrawingSummaryDto,
  DrawingThumbnailUploadDto,
  HealthStatus,
  LayoutTilesManifestDto,
  RevisionSummaryDto,
  SnapshotUploadDto,
  UploadDrawingOptions,
  XCadClientOptions,
} from './types.js';
import {
  deserializeAnnotationDto,
  deserializeAnnotationReplyDto,
} from './markup/deserialize.js';
import {
  ALL_WORKBENCH_CAPABILITIES,
  isXCadCapability,
  type AnnotationItem,
  type BookmarkItem,
  type CreateAnnotationPayload,
  type CreateBookmarkPayload,
  type CreateReplyPayload,
  type PatchAnnotationPayload,
  type ReanchorAnnotationPayload,
  type ReanchorPendingDto,
  type ReplyCreatedDto,
  type SessionInfoDto,
  type XCadCapability,
} from './markup/types.js';

/** Structured HTTP `409 Conflict` error returned on same-field concurrent annotation edits. */
export class AnnotationConflictError extends Error {
  readonly status = 409 as const;
  readonly latest: AnnotationItem;
  readonly conflictingFields: string[];
  readonly deleted: boolean;

  constructor(
    message: string,
    latest: AnnotationItem,
    conflictingFields: string[],
    deleted: boolean,
  ) {
    super(message);
    this.name = 'AnnotationConflictError';
    this.latest = latest;
    this.conflictingFields = conflictingFields;
    this.deleted = deleted;
  }
}

export const SDK_VERSION = '0.1.1';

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
export * from './markup/deserialize.js';
export * from './markup/manager.js';
export * from './collab/collab-client.js';
export * from './collab/snapshot-crop.js';
export * from './watermark.js';
export * from './capture.js';
export * from './embed-bridge.js';
export * from './ucs-icon.js';
export { XCadSDK, STANDALONE_SDK_VERSION } from './standalone/xcad-sdk.js';
export {
  XCadAnnotationsEngine,
  SDK_ANNOTATION_COLORS,
  SDK_ANNOTATION_LINE_WIDTHS,
} from './standalone/annotations-engine.js';
export { XCadAnnotationPopovers, DEFAULT_SDK_STAMP_CATALOG } from './standalone/annotation-popovers.js';
export { XCAD_SDK_SCOPED_CSS, ensureSdkStylesInjected } from './standalone/styles.js';
export { XCadSdkHud, isToolbarGroupHidden, isToolbarItemHidden } from './standalone/hud.js';
export {
  REMIX_ICON_PATHS,
  SDK_ICON_REMIX_COMPONENTS,
  createRemixIconSvg,
  type RemixIconName,
} from './standalone/icons.js';
export { XCadSdkTips } from './standalone/tips.js';
export { getSdkStrings, type XCadSdkStrings } from './standalone/i18n.js';
export type {
  XCadAnnotationAttachment,
  XCadAnnotationChangeEvent,
  XCadAnnotationContent,
  XCadAnnotationEnvelope,
  XCadAnnotationsController,
  XCadBackgroundMode,
  XCadChangeLayoutEvent,
  XCadCommandTriggerEvent,
  XCadLayerInfo,
  XCadLayoutInfo,
  XCadMeasureResultEvent,
  XCadMeasureToolKind,
  XCadMeasuresController,
  XCadPhotoPinHookContext,
  XCadPhotoPinHooks,
  XCadRenderOptions,
  XCadRenderSource,
  XCadReviewHookContext,
  XCadReviewHooks,
  XCadSdkEventListener,
  XCadSdkEventMap,
  XCadSdkEventName,
  XCadSdkLanguage,
  XCadSdkOptions,
  XCadStampCatalogItem,
  XCadStampData,
  XCadStampHookContext,
  XCadStampHooks,
  XCadSwitchLayerEvent,
  XCadTextHookContext,
  XCadTextHooks,
  XCadTipsApi,
  XCadToolbarGroupKey,
  XCadToolbarHideItems,
  XCadZoomEvent,
} from './standalone/types.js';
export { CadCamera } from './camera.js';
export {
  ASCII_ADVANCE_PER_MILLE,
  NON_FULLWIDTH_RUNS,
  computeCadCharAdvanceNorm,
  isCadCjkChar,
  isFixedHalfwidthCjkFamily,
  lookupCjkAdvanceNorm,
} from './cjk-metrics-table.js';
export {
  ATLAS_SIZE,
  DEFAULT_GLYPH_FONT_FAMILY,
  GLYPH_PADDING_PX,
  GlyphAtlas,
  INITIAL_ATLAS_LAYERS,
  MAX_ATLAS_LAYERS,
  QUANTIZED_FONT_BUCKETS,
  SUBPIXEL_TEXT_CULL_PX,
  makeGlyphFontKey,
  normalizeCanonicalFontFamily,
  resolveGlyphFontStack,
  selectQuantizedFontBucket,
  type GlyphFontStyle,
  type GlyphMetrics,
  type QuantizedFontBucket,
} from './glyph-atlas.js';
export {
  DELTA_L_MIN,
  TEXT_VERTEX_STRIDE,
  packLayerAndAtlasPage,
  resolveSceneColorCpu,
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
  buildTileDescriptorsFromArchive,
  buildTileDescriptorsFromLod0,
  type MultiSceneSheetStreamTarget,
  type MultiSceneTileSchedulerOptions,
  type TileFetchClientLike,
  type TileStreamDescriptor,
  type TileStreamerOptions,
} from './tile-streamer.js';
export {
  IncrementalArchiveStreamBuffer,
  decodeInlineRasterSlice,
  resolveStandaloneXcfSource,
  type DecodedInlineRaster,
  type ResolvedStandaloneXcf,
} from './standalone-loader.js';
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
  type CaptureSceneRenderOptions,
  type Pass2Batch,
  type SceneRenderPassOptions,
  type TileGpuSlot,
} from './renderer.js';
export {
  XCadViewer,
  type CaptureViewerViewportOptions,
  type LoadSceneOptions,
} from './viewer.js';
export {
  LAYOUT_FLAG_ACTIVE,
  LAYOUT_FLAG_UCSICON_OFF,
  LINE_FLAG_LITERAL_COLOR,
  RAS0_MIME_BMP,
  RAS0_MIME_GIF,
  RAS0_MIME_JPEG,
  RAS0_MIME_PNG,
  SUBFRAME_KIND_LOD0,
  SUBFRAME_KIND_SEARCH_INDEX,
  SUBFRAME_KIND_TILE,
  SharedXcfWorkerBridge,
  TEXT_FLAG_LITERAL_COLOR,
  TRI_FLAG_LITERAL_COLOR,
  XCF_MODE_PROGRESSIVE_ARCHIVE,
  inspectXcfHeader,
  makeSceneKey,
  parseProgressiveArchiveDirectory,
  type SceneBackgroundHydrationResult,
  type SearchIndexSummary,
  type TextSearchMatch,
  type TextSearchOptions,
  type XcfCharBox,
  type XcfHeaderInspection,
  type XcfImageMeta,
  type XcfInlineRasterSlice,
  type XcfProgressiveArchiveDirectory,
  type XcfSubframeEntry,
  type XcfSubframeKind,
  type XcfTileMeta,
} from 'xcad-wasm-worker';

/**
 * Framework-free embeddable API client for `xcad-server`.
 */
export class XCadClient {
  private readonly baseUrl: string;
  private readonly hasCustomFetch: boolean;
  private readonly fetchFn: typeof fetch;
  private authToken: string | undefined;
  private userSub: string | undefined;
  private userName: string | undefined;
  private disposed = false;

  constructor(options: XCadClientOptions = {}) {
    this.baseUrl = (options.baseUrl ?? 'http://127.0.0.1:8090').replace(/\/+$/, '');
    this.hasCustomFetch = typeof options.fetchImpl === 'function';
    this.fetchFn = options.fetchImpl ?? globalThis.fetch.bind(globalThis);
    this.authToken = options.authToken;
    this.userSub = options.userSub;
    this.userName = options.userName;
  }

  /** Updates the in-memory Bearer token (used by `XCadEmbedBridge` `xcad:init` handoff). */
  setAuthToken(token: string | undefined): void {
    this.assertActive();
    const trimmed = token?.trim();
    this.authToken = trimmed && trimmed.length > 0 ? trimmed : undefined;
  }

  /** Updates Open-mode reviewer identity headers (`X-XCad-User-Sub` / `X-XCad-User-Name`, RFC 3986 encoded). */
  setUserIdentity(identity: { userSub?: string; userName?: string }): void {
    this.assertActive();
    if (identity.userSub !== undefined) this.userSub = identity.userSub;
    if (identity.userName !== undefined) this.userName = identity.userName;
  }

  /** Returns the configured API base URL (empty string means same-origin). */
  getBaseUrl(): string {
    return this.baseUrl;
  }

  /** Returns the configured Bearer auth token if present. */
  getAuthToken(): string | undefined {
    return this.authToken;
  }

  /** Returns the current Open-mode identity overrides. */
  getUserIdentity(): { userSub?: string; userName?: string } {
    const out: { userSub?: string; userName?: string } = {};
    if (this.userSub !== undefined) out.userSub = this.userSub;
    if (this.userName !== undefined) out.userName = this.userName;
    return out;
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

  /** Fetches drawing metadata and layout directory via `GET /api/v1/drawings/{doc_id}[?revId=...]`. */
  async getDrawing(docId: string, revId?: string): Promise<DrawingDetailDto> {
    this.assertActive();
    const qs = revId ? `?revId=${encodeURIComponent(revId)}` : '';
    const response = await this.fetchFn(
      this.resolveUrl(`/api/v1/drawings/${encodeURIComponent(docId)}${qs}`),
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

  /** Lists all revisions for a drawing (`rev_no DESC`) via `GET /api/v1/drawings/{doc_id}/revisions`. */
  async listRevisions(docId: string): Promise<RevisionSummaryDto[]> {
    this.assertActive();
    const response = await this.fetchFn(
      this.resolveUrl(`/api/v1/drawings/${encodeURIComponent(docId)}/revisions`),
      {
        method: 'GET',
        headers: this.buildHeaders({ Accept: 'application/json' }),
      },
    );
    if (!response.ok) {
      throw new Error(await readApiErrorMessage(response, 'Failed to list revisions'));
    }
    return (await response.json()) as RevisionSummaryDto[];
  }

  /**
   * Uploads a new revision (`V2+`) to an existing `doc_id` via multipart
   * `POST /api/v1/drawings/{doc_id}/revisions`, with optional XHR upload progress
   * (`options?.onUploadProgress`) and `AbortSignal` (`options?.signal`).
   */
  async uploadRevision(
    docId: string,
    cadFile: Blob,
    cadFilename?: string,
    companionImages?: readonly CompanionImageUpload[],
    options?: UploadDrawingOptions,
  ): Promise<DrawingDetailDto> {
    return this.postMultipartDrawing(
      this.resolveUrl(`/api/v1/drawings/${encodeURIComponent(docId)}/revisions`),
      'Failed to upload drawing revision',
      cadFile,
      cadFilename,
      companionImages,
      options,
    );
  }

  /**
   * Rolls back / deletes an unconfirmed revision via
   * `DELETE /api/v1/drawings/{doc_id}/revisions/{rev_id}`.
   * Treats `204`, `200`, and `404` as idempotent clean removal; throws on `401`/`403`/`409`/`5xx`.
   */
  async deleteRevision(
    docId: string,
    revId: string,
    signal?: AbortSignal,
    rollbackToken?: string,
  ): Promise<void> {
    this.assertActive();
    if (signal?.aborted) throw createAbortError();
    const extraHeaders: Record<string, string> = { Accept: 'application/json' };
    if (rollbackToken?.trim()) {
      extraHeaders['X-XCad-Rollback-Token'] = rollbackToken.trim();
    }
    const response = await this.fetchFn(
      this.resolveUrl(
        `/api/v1/drawings/${encodeURIComponent(docId)}/revisions/${encodeURIComponent(revId)}`,
      ),
      {
        method: 'DELETE',
        headers: this.buildHeaders(extraHeaders),
        ...(signal ? { signal } : {}),
      },
    );
    if (response.status === 204 || response.status === 200 || response.status === 404) {
      return;
    }
    throw new Error(await readApiErrorMessage(response, 'Failed to delete drawing revision'));
  }

  /** Uploads a `.dwg` or `.dxf` file via multipart `POST /api/v1/drawings`. */
  async uploadDrawing(
    file: Blob,
    filename?: string,
    options?: UploadDrawingOptions,
  ): Promise<DrawingDetailDto> {
    return this.uploadDrawingWithAssets(file, filename, undefined, options);
  }

  /**
   * Uploads a primary `.dwg` / `.dxf` drawing alongside `0..64` companion raster images
   * in a single multipart `POST /api/v1/drawings` request.
   */
  async uploadDrawingWithAssets(
    cadFile: Blob,
    cadFilename?: string,
    companionImages?: readonly CompanionImageUpload[],
    options?: UploadDrawingOptions,
  ): Promise<DrawingDetailDto> {
    return this.postMultipartDrawing(
      this.resolveUrl('/api/v1/drawings'),
      'Failed to convert drawing',
      cadFile,
      cadFilename,
      companionImages,
      options,
    );
  }

  private async postMultipartDrawing(
    url: string,
    errorFallback: string,
    cadFile: Blob,
    cadFilename?: string,
    companionImages?: readonly CompanionImageUpload[],
    options?: UploadDrawingOptions,
  ): Promise<DrawingDetailDto> {
    this.assertActive();
    const signal = options?.signal;
    if (signal?.aborted) throw createAbortError();

    const form = new FormData();
    const resolvedName =
      cadFilename ?? (cadFile instanceof File && cadFile.name ? cadFile.name : 'drawing.dxf');
    form.append('file', cadFile, resolvedName);
    let approxTotalBytes = cadFile.size;
    if (companionImages && companionImages.length > 0) {
      for (const img of companionImages) {
        form.append('images', img.file, img.filename);
        approxTotalBytes += img.file.size;
      }
    }

    const onUploadProgress = options?.onUploadProgress;
    const headers = this.buildHeaders({ Accept: 'application/json' });

    if (
      !this.hasCustomFetch &&
      typeof XMLHttpRequest !== 'undefined' &&
      (typeof onUploadProgress === 'function' || signal !== undefined)
    ) {
      return new Promise<DrawingDetailDto>((resolve, reject) => {
        const xhr = new XMLHttpRequest();
        let settled = false;
        let uploadBodySent = false;
        const finish = (err: Error | null, detail?: DrawingDetailDto) => {
          if (settled) return;
          settled = true;
          signal?.removeEventListener('abort', onAbort);
          if (err) reject(err);
          else resolve(detail!);
        };
        const onAbort = () => {
          if (uploadBodySent) {
            // Request body already reached server; let 201 response arrive so callers can DELETE docId/revId.
            return;
          }
          xhr.abort();
          finish(createAbortError());
        };
        signal?.addEventListener('abort', onAbort, { once: true });

        xhr.open('POST', url, true);
        for (const [key, value] of Object.entries(headers)) {
          xhr.setRequestHeader(key, value);
        }
        if (xhr.upload) {
          xhr.upload.onprogress = (ev: ProgressEvent) => {
            const total = ev.lengthComputable && ev.total > 0 ? ev.total : approxTotalBytes;
            if (ev.lengthComputable && ev.total > 0 && ev.loaded >= ev.total) {
              uploadBodySent = true;
            }
            onUploadProgress?.(ev.loaded, total);
          };
          xhr.upload.onload = () => {
            uploadBodySent = true;
          };
        }
        xhr.onabort = () => finish(createAbortError());
        xhr.onerror = () =>
          finish(
            signal?.aborted
              ? createAbortError()
              : new Error(`${errorFallback} (network error)`),
          );
        xhr.onload = () => {
          if (xhr.status >= 200 && xhr.status < 300) {
            try {
              finish(null, JSON.parse(xhr.responseText) as DrawingDetailDto);
            } catch {
              finish(
                signal?.aborted
                  ? createAbortError()
                  : new Error(`Invalid drawing response payload (HTTP ${xhr.status})`),
              );
            }
            return;
          }
          if (signal?.aborted) {
            finish(createAbortError());
            return;
          }
          let msg = `${errorFallback} (HTTP ${xhr.status})`;
          try {
            const body = JSON.parse(xhr.responseText) as { message?: string };
            if (typeof body.message === 'string' && body.message.trim().length > 0) {
              msg = `${body.message} (HTTP ${xhr.status})`;
            }
          } catch {
            // Fallback to status message above.
          }
          finish(new Error(msg));
        };
        xhr.send(form);
      });
    }

    let response: Response;
    try {
      response = await this.fetchFn(url, {
        method: 'POST',
        headers,
        body: form,
      });
    } catch (err) {
      if (signal?.aborted) {
        throw createAbortError();
      }
      throw err;
    }
    if (!response.ok) {
      if (signal?.aborted) {
        throw createAbortError();
      }
      throw new Error(await readApiErrorMessage(response, errorFallback));
    }
    let detail: DrawingDetailDto;
    try {
      detail = (await response.json()) as DrawingDetailDto;
    } catch (err) {
      if (signal?.aborted) {
        throw createAbortError();
      }
      throw err;
    }
    if (!signal?.aborted) {
      onUploadProgress?.(approxTotalBytes, approxTotalBytes);
    }
    return detail;
  }

  /**
   * Snapshots the current API base URL, transport, and authorization headers into an isolated
   * `DELETE /api/v1/drawings/{doc_id}` rollback closure so unconfirmed staged drawings can still
   * be deleted under the original tenant's credentials even if `setAuthToken()` switches tenants.
   */
  createDrawingRollbackDeleter(): (
    docId: string,
    signal?: AbortSignal,
    rollbackToken?: string,
  ) => Promise<void> {
    this.assertActive();
    const fetchFn = this.fetchFn;
    const baseUrl = this.baseUrl;
    const baseHeaders = this.buildHeaders({ Accept: 'application/json' });
    return async (
      docId: string,
      signal?: AbortSignal,
      rollbackToken?: string,
    ): Promise<void> => {
      if (signal?.aborted) throw createAbortError();
      const path = `/api/v1/drawings/${encodeURIComponent(docId)}`;
      const url = `${baseUrl}${path}`;
      const headers = rollbackToken?.trim()
        ? { ...baseHeaders, 'X-XCad-Rollback-Token': rollbackToken.trim() }
        : baseHeaders;
      const response = await fetchFn(url, {
        method: 'DELETE',
        headers,
        ...(signal ? { signal } : {}),
      });
      if (response.status === 204 || response.status === 200 || response.status === 404) {
        return;
      }
      throw new Error(await readApiErrorMessage(response, 'Failed to delete drawing'));
    };
  }

  /**
   * Snapshots the current API base URL, transport, and authorization headers into an isolated
   * `DELETE /api/v1/drawings/{doc_id}/revisions/{rev_id}` rollback closure so unconfirmed staged
   * revisions can still be rolled back under the original tenant's credentials across token switches.
   */
  createRevisionRollbackDeleter(): (
    docId: string,
    revId: string,
    signal?: AbortSignal,
    rollbackToken?: string,
  ) => Promise<void> {
    this.assertActive();
    const fetchFn = this.fetchFn;
    const baseUrl = this.baseUrl;
    const baseHeaders = this.buildHeaders({ Accept: 'application/json' });
    return async (
      docId: string,
      revId: string,
      signal?: AbortSignal,
      rollbackToken?: string,
    ): Promise<void> => {
      if (signal?.aborted) throw createAbortError();
      const path = `/api/v1/drawings/${encodeURIComponent(docId)}/revisions/${encodeURIComponent(revId)}`;
      const headers = rollbackToken?.trim()
        ? { ...baseHeaders, 'X-XCad-Rollback-Token': rollbackToken.trim() }
        : baseHeaders;
      const response = await fetchFn(`${baseUrl}${path}`, {
        method: 'DELETE',
        headers,
        ...(signal ? { signal } : {}),
      });
      if (response.status === 204 || response.status === 200 || response.status === 404) {
        return;
      }
      throw new Error(await readApiErrorMessage(response, 'Failed to delete drawing revision'));
    };
  }

  /**
   * Deletes a drawing via `DELETE /api/v1/drawings/{doc_id}`.
   * Treats `204`, `200`, and `404` as idempotent clean removal; throws on `401`/`403`/`5xx`.
   */
  async deleteDrawing(
    docId: string,
    signal?: AbortSignal,
    rollbackToken?: string,
  ): Promise<void> {
    this.assertActive();
    if (signal?.aborted) throw createAbortError();
    const extraHeaders: Record<string, string> = { Accept: 'application/json' };
    if (rollbackToken?.trim()) {
      extraHeaders['X-XCad-Rollback-Token'] = rollbackToken.trim();
    }
    const response = await this.fetchFn(
      this.resolveUrl(`/api/v1/drawings/${encodeURIComponent(docId)}`),
      {
        method: 'DELETE',
        headers: this.buildHeaders(extraHeaders),
        ...(signal ? { signal } : {}),
      },
    );
    if (response.status === 204 || response.status === 200 || response.status === 404) {
      return;
    }
    throw new Error(await readApiErrorMessage(response, 'Failed to delete drawing'));
  }

  /**
   * Persists a PNG thumbnail for a drawing via `PUT /api/v1/drawings/{doc_id}/thumbnail`.
   */
  async uploadDrawingThumbnail(
    docId: string,
    pngBlob: Blob,
    signal?: AbortSignal,
  ): Promise<DrawingThumbnailUploadDto> {
    this.assertActive();
    if (signal?.aborted) throw createAbortError();
    const response = await this.fetchFn(
      this.resolveUrl(`/api/v1/drawings/${encodeURIComponent(docId)}/thumbnail`),
      {
        method: 'PUT',
        headers: this.buildHeaders({
          Accept: 'application/json',
          'Content-Type': 'image/png',
        }),
        body: pngBlob,
        ...(signal ? { signal } : {}),
      },
    );
    if (!response.ok) {
      throw new Error(await readApiErrorMessage(response, 'Failed to upload drawing thumbnail'));
    }
    return (await response.json()) as DrawingThumbnailUploadDto;
  }

  /**
   * Downloads a persisted drawing thumbnail `Blob` via `GET`, attaching auth headers only
   * when `thumbnailUrl` resolves to the same origin as the configured API base URL.
   */
  async fetchDrawingThumbnailBlob(thumbnailUrl: string, signal?: AbortSignal): Promise<Blob> {
    this.assertActive();
    if (signal?.aborted) throw createAbortError();
    const resolved = this.resolveUrl(thumbnailUrl);
    const sameOrigin = this.isSameApiOrigin(thumbnailUrl);
    const response = await this.fetchFn(resolved, {
      method: 'GET',
      headers: this.buildHeaders({ Accept: 'image/*' }, sameOrigin),
      ...(signal ? { signal } : {}),
    });
    if (!response.ok) {
      throw new Error(await readApiErrorMessage(response, 'Failed to fetch drawing thumbnail'));
    }
    return response.blob();
  }

  /**
   * Stage-2 companion raster image upload via `POST /api/v1/drawings/{doc_id}/images[?revId=...]`.
   * Returns updated `DrawingDetailDto` (`missingImages`, `rasterBindings`) without re-encoding XCF.
   */
  async uploadCompanionImages(
    docId: string,
    images: readonly CompanionImageUpload[],
    revId?: string,
  ): Promise<DrawingDetailDto> {
    this.assertActive();
    const form = new FormData();
    for (const img of images) {
      form.append('images', img.file, img.filename);
    }
    const qs = revId ? `?revId=${encodeURIComponent(revId)}` : '';
    const response = await this.fetchFn(
      this.resolveUrl(`/api/v1/drawings/${encodeURIComponent(docId)}/images${qs}`),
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
    onDownloadProgress?: (loadedBytes: number, totalBytes: number | null) => void,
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
      if (!onDownloadProgress) {
        return response.arrayBuffer();
      }
      const enc = response.headers?.get?.('Content-Encoding')?.trim().toLowerCase() ?? '';
      const rawLen = !enc || enc === 'identity' ? (response.headers?.get?.('Content-Length') ?? null) : null;
      const parsedLen = rawLen !== null && /^\s*\d+\s*$/.test(rawLen) ? Number(rawLen.trim()) : Number.NaN;
      const totalBytes = Number.isSafeInteger(parsedLen) && parsedLen > 0 ? parsedLen : null;
      if (response.body && typeof response.body.getReader === 'function') {
        const reader = response.body.getReader();
        const chunks: Uint8Array[] = [];
        let loadedBytes = 0;
        try {
          while (true) {
            if (signal?.aborted) {
              void reader.cancel().catch(() => {});
              throw createAbortError();
            }
            const { done, value } = await reader.read();
            if (done) break;
            if (value && value.byteLength > 0) {
              chunks.push(value);
              loadedBytes += value.byteLength;
              onDownloadProgress(loadedBytes, totalBytes);
            }
          }
        } catch (err) {
          void reader.cancel().catch(() => {});
          if (signal?.aborted) throw createAbortError();
          throw err;
        }
        const merged = new Uint8Array(loadedBytes);
        let offset = 0;
        for (const chunk of chunks) {
          merged.set(chunk, offset);
          offset += chunk.byteLength;
        }
        return merged.buffer;
      }
      const buf = await response.arrayBuffer();
      onDownloadProgress(buf.byteLength, totalBytes ?? buf.byteLength);
      return buf;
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
    onDownloadProgress?: (loadedBytes: number, totalBytes: number | null) => void,
  ): Promise<ArrayBuffer> {
    return this.fetchXcfBinaryWith202Backoff(
      xcfUrl,
      'Layout XCF conversion',
      signal,
      maxRetries,
      false,
      onDownloadProgress,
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

  /** Queries public pre-auth embed policy (`GET /api/v1/embed/config`) for Bearer-mode iframe & SSO bootstrap (`S-02`). */
  async getEmbedConfig(): Promise<{
    authMode: 'open' | 'bearer';
    watermarkEnforced: boolean;
    embedAllowedOrigins: string[];
    ssoMode?: 'oidc' | 'external' | null;
    ssoLoginUrl?: string | null;
    ssoLogoutUrl?: string | null;
  }> {
    this.assertActive();
    const response = await this.fetchFn(this.resolveUrl('/api/v1/embed/config'), {
      method: 'GET',
      headers: { Accept: 'application/json' },
    });
    if (!response.ok) {
      throw new Error(await readApiErrorMessage(response, 'Failed to fetch embed config'));
    }
    const raw = (await response.json()) as {
      authMode?: string;
      watermarkEnforced?: boolean;
      embedAllowedOrigins?: string[];
      ssoMode?: string | null;
      ssoLoginUrl?: string | null;
      ssoLogoutUrl?: string | null;
    };
    const ssoMode =
      raw.ssoMode === 'oidc' || raw.ssoMode === 'external' ? raw.ssoMode : null;
    const ssoLoginUrl =
      typeof raw.ssoLoginUrl === 'string' && raw.ssoLoginUrl.trim().length > 0
        ? raw.ssoLoginUrl.trim()
        : null;
    const ssoLogoutUrl =
      typeof raw.ssoLogoutUrl === 'string' && raw.ssoLogoutUrl.trim().length > 0
        ? raw.ssoLogoutUrl.trim()
        : null;
    return {
      authMode: raw.authMode === 'bearer' ? 'bearer' : 'open',
      watermarkEnforced: Boolean(raw.watermarkEnforced),
      embedAllowedOrigins: Array.isArray(raw.embedAllowedOrigins)
        ? raw.embedAllowedOrigins.map(String)
        : [],
      ...(ssoMode !== null ? { ssoMode } : {}),
      ...(ssoLoginUrl !== null ? { ssoLoginUrl } : {}),
      ...(ssoLogoutUrl !== null ? { ssoLogoutUrl } : {}),
    };
  }

  /** Queries `GET /api/v1/session` for active auth mode, atomic capabilities, and watermark policy. */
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
      user?: {
        sub?: string;
        displayName?: string;
        roleLabel?: string | null;
        capabilities?: unknown[];
      };
      userSub?: string;
      userName?: string;
      roleLabel?: string | null;
      capabilities?: unknown[];
      watermarkEnforced?: boolean;
      docScope?: string | null;
      embedAllowedOrigins?: string[];
    };
    const authMode = raw.authMode ?? 'open';
    const rawCaps = Array.isArray(raw.user?.capabilities)
      ? raw.user.capabilities
      : Array.isArray(raw.capabilities)
        ? raw.capabilities
        : null;
    const capabilities: XCadCapability[] = rawCaps
      ? rawCaps.filter(isXCadCapability)
      : authMode === 'open'
        ? [...ALL_WORKBENCH_CAPABILITIES]
        : [];
    const rawRoleLabel =
      typeof raw.user?.roleLabel === 'string'
        ? raw.user.roleLabel.trim()
        : typeof raw.roleLabel === 'string'
          ? raw.roleLabel.trim()
          : '';
    const out: SessionInfoDto = {
      authMode,
      userSub: raw.user?.sub ?? raw.userSub ?? 'local-reviewer',
      userName: raw.user?.displayName ?? raw.userName ?? '演示用户',
      roleLabel: rawRoleLabel.length > 0 ? rawRoleLabel : null,
      capabilities,
      watermarkEnforced: Boolean(raw.watermarkEnforced),
      docScope: typeof raw.docScope === 'string' && raw.docScope.trim().length > 0 ? raw.docScope.trim() : null,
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
    if (payload.attachments !== undefined) wireBody['attachments'] = payload.attachments;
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
    if (payload.patch.attachments !== undefined) {
      wirePatch['attachments'] = payload.patch.attachments;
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
    if (response.status === 409) {
      throw await parseConflictError(response, 'Concurrent annotation edit conflict');
    }
    if (!response.ok) {
      throw new Error(await readApiErrorMessage(response, 'Failed to patch annotation'));
    }
    return deserializeAnnotationDto(await response.json());
  }

  /**
   * Appends a review reply (with optional role-gated `statusTransition`) via
   * `POST /api/v1/drawings/{doc_id}/annotations/{annotation_id}/replies`.
   */
  async addAnnotationReply(
    docId: string,
    annotationId: string,
    payload: CreateReplyPayload,
  ): Promise<ReplyCreatedDto> {
    this.assertActive();
    const wireBody: Record<string, unknown> = { body: payload.body };
    if (payload.statusTransition !== undefined && payload.statusTransition !== null) {
      wireBody['statusTransition'] = payload.statusTransition;
    }
    if (payload.baseRev !== undefined) {
      wireBody['baseRev'] = payload.baseRev;
    }
    const response = await this.fetchFn(
      this.resolveUrl(
        `/api/v1/drawings/${encodeURIComponent(docId)}/annotations/${encodeURIComponent(annotationId)}/replies`,
      ),
      {
        method: 'POST',
        headers: this.buildHeaders({
          Accept: 'application/json',
          'Content-Type': 'application/json',
        }),
        body: JSON.stringify(wireBody),
      },
    );
    if (response.status === 409) {
      throw await parseConflictError(response, 'Concurrent status conflict on reply');
    }
    if (!response.ok) {
      throw new Error(await readApiErrorMessage(response, 'Failed to add annotation reply'));
    }
    const raw = (await response.json()) as { annotation: unknown; reply: unknown };
    const annotation = deserializeAnnotationDto(raw.annotation);
    const reply = deserializeAnnotationReplyDto(raw.reply, annotation.annotationId);
    return { annotation, reply };
  }

  /**
   * One-click re-snap for a `moved` annotation onto `targetRevId` via
   * `POST /api/v1/drawings/{doc_id}/annotations/{annotation_id}/reanchor`.
   * Returns `ReanchorPendingDto` on HTTP 202 when target revision tiles are still building.
   */
  async reanchorAnnotation(
    docId: string,
    annotationId: string,
    payload: ReanchorAnnotationPayload,
  ): Promise<AnnotationItem | ReanchorPendingDto> {
    this.assertActive();
    const response = await this.fetchFn(
      this.resolveUrl(
        `/api/v1/drawings/${encodeURIComponent(docId)}/annotations/${encodeURIComponent(annotationId)}/reanchor`,
      ),
      {
        method: 'POST',
        headers: this.buildHeaders({
          Accept: 'application/json',
          'Content-Type': 'application/json',
        }),
        body: JSON.stringify({
          targetRevId: payload.targetRevId,
          baseRev: payload.baseRev,
        }),
      },
    );
    if (response.status === 202) {
      const pending = (await response.json()) as Partial<ReanchorPendingDto>;
      return {
        status: 'building',
        driftPending: true,
        message: pending.message ?? 'Target revision layout is still building',
      };
    }
    if (response.status === 409) {
      throw await parseConflictError(response, 'Concurrent geometry conflict during reanchor');
    }
    if (!response.ok) {
      throw new Error(await readApiErrorMessage(response, 'Failed to reanchor annotation'));
    }
    return deserializeAnnotationDto(await response.json());
  }

  /**
   * Uploads a cropped `320x240` PNG problem snapshot into `VolumeKind::ReviewMedia (vol=3)`
   * via `POST /api/v1/drawings/{doc_id}/snapshots`.
   */
  async uploadSnapshot(docId: string, pngBlob: Blob): Promise<SnapshotUploadDto> {
    this.assertActive();
    const response = await this.fetchFn(
      this.resolveUrl(`/api/v1/drawings/${encodeURIComponent(docId)}/snapshots`),
      {
        method: 'POST',
        headers: this.buildHeaders({
          Accept: 'application/json',
          'Content-Type': 'image/png',
        }),
        body: pngBlob,
      },
    );
    if (!response.ok) {
      throw new Error(await readApiErrorMessage(response, 'Failed to upload review snapshot'));
    }
    return (await response.json()) as SnapshotUploadDto;
  }

  /**
   * Downloads an authorized `vol=3` problem snapshot `Blob` via
   * `GET /api/v1/drawings/{doc_id}/snapshots/{snapshot_hash_hex}`, preserving
   * `Authorization: Bearer` & `X-XCad-User-*` headers so thumbnails never 401 in Bearer mode.
   */
  async fetchSnapshotBlob(
    docId: string,
    snapshotHashHex: string,
    signal?: AbortSignal,
  ): Promise<Blob> {
    this.assertActive();
    if (signal?.aborted) throw createAbortError();
    const response = await this.fetchFn(
      this.resolveUrl(
        `/api/v1/drawings/${encodeURIComponent(docId)}/snapshots/${encodeURIComponent(snapshotHashHex)}`,
      ),
      {
        method: 'GET',
        headers: this.buildHeaders({ Accept: 'image/png,image/*' }),
        ...(signal ? { signal } : {}),
      },
    );
    if (!response.ok) {
      throw new Error(await readApiErrorMessage(response, 'Failed to fetch review snapshot'));
    }
    return response.blob();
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

async function parseConflictError(
  response: Response,
  fallback: string,
): Promise<AnnotationConflictError> {
  try {
    const body = (await response.json()) as {
      message?: string;
      latest?: unknown;
      conflictingFields?: unknown;
      deleted?: unknown;
    };
    const latest = deserializeAnnotationDto(body.latest ?? {});
    const fields = Array.isArray(body.conflictingFields)
      ? body.conflictingFields.map(String)
      : [];
    const deleted = Boolean(body.deleted);
    const msg =
      typeof body.message === 'string' && body.message.trim().length > 0
        ? body.message
        : fallback;
    return new AnnotationConflictError(msg, latest, fields, deleted);
  } catch {
    return new AnnotationConflictError(fallback, deserializeAnnotationDto({}), [], false);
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
