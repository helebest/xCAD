import type {
  SharedXcfWorkerBridge,
  XcfImageMeta,
  XcfLayerMeta,
  XcfLayoutMeta,
  XcfModeValue,
  XcfSceneHeadMeta,
  XcfTileMeta,
  XcfViewportMeta,
} from 'xcad-wasm-worker';
import type { SharedGpuContext } from './gpu-context.js';
import type { XCadClient } from './index.js';
import type { GpuResourcePool } from './resource-pool.js';

export type BackgroundTheme = 'dark' | 'light' | 'gray';
export type ViewerTool = 'pan' | 'zoom-window';

export interface HealthStatus {
  status: string;
  engine: string;
  xcfVersion: number;
}

export interface LayoutDto {
  layoutId: string;
  layoutIndex: number;
  name: string;
  isPaper: boolean;
  primCount: number;
  xcfRawLen: number;
  xcfStoredLen: number;
  etag: string;
  xcfUrl: string;
  xcfMode?: number;
  tileCount?: number;
  conversionState?: string;
  layoutGeneration?: number;
  encoderVersion?: number;
  tilesUrl?: string;
  searchUrl?: string;
}

export interface DrawingSummaryDto {
  docId: string;
  title: string;
  latestRevId: string | null;
  createdAtMs: number;
  updatedAtMs: number;
  fileSizeBytes?: number | null;
  thumbnailUrl?: string | null;
}

export interface DrawingDetailDto {
  docId: string;
  title: string;
  revId: string | null;
  revNo: number | null;
  sourceSha256: string | null;
  sourceFormat: string | null;
  status: string | null;
  createdAtMs: number;
  layouts: LayoutDto[];
  missingImages?: string[];
  rasterBindings?: Record<string, string>;
  fileSizeBytes?: number | null;
  thumbnailUrl?: string | null;
}

export interface RevisionSummaryDto {
  revId: string;
  docId: string;
  revNo: number;
  sourceSha256: string;
  sourceFormat: string;
  status: string;
  createdAtMs: number;
  fileSizeBytes?: number | null;
}

export interface SnapshotUploadDto {
  snapshotHashHex: string;
  mimeType: string;
  width: number;
  height: number;
  url: string;
}

export interface TileManifestEntryDto {
  tileId: number;
  hilbertCode: number;
  bboxRte: [number, number, number, number];
  primCount: number;
  xcfRawLen: number;
  xcfStoredLen: number;
  etagXxh3: string;
  state: 'ready' | 'building' | 'failed' | string;
  xcfUrl: string;
}

export interface LayoutTilesManifestDto {
  docId: string;
  layoutId: string;
  xcfMode: number;
  conversionState: string;
  layoutGeneration: number;
  encoderVersion?: number;
  searchState: 'ready' | 'building' | 'failed' | 'none' | string;
  searchEtag: string;
  searchUrl: string;
  tileCount: number;
  tiles: TileManifestEntryDto[];
}

export interface CompanionImageUpload {
  file: Blob;
  filename: string;
}

export interface UploadDrawingOptions {
  signal?: AbortSignal;
  onUploadProgress?: (loadedBytes: number, totalBytes: number) => void;
}

export interface DrawingThumbnailUploadDto {
  docId: string;
  thumbnailHashHex: string;
  thumbnailUrl: string;
}

export type StandaloneXcfSource = ArrayBuffer | Uint8Array | string;

export interface StandaloneXcfLoadProgress {
  phase: 'probe' | 'download' | 'decode';
  loadedBytes: number;
  totalBytes: number | null;
  percent: number | null;
}

export interface LoadStandaloneXcfOptions {
  /** Optional scene key override (defaults to viewer's default scene key). */
  sceneKey?: string;
  /** Optional HTTP request headers forwarded on URL Range / stream requests. */
  headers?: Record<string, string>;
  /** Fit camera to scene extents on load (default `true`; pass `false` to preserve camera on hot-swap). */
  defaultViewport?: boolean;
  /** Optional AbortSignal to cancel loading or streaming. */
  signal?: AbortSignal;
  /** Optional custom `fetch` implementation (useful in tests or proxied hosts). */
  fetchImpl?: typeof fetch;
  /** Optional callback fired once Phase-B background hydration (RAS0 textures, SnapPack, inline search) finishes. */
  onBackgroundHydrated?: () => void;
  /** Optional streaming download and decode stage progress callback. */
  onProgress?: (progress: StandaloneXcfLoadProgress) => void;
}

export interface XCadClientOptions {
  baseUrl?: string;
  fetchImpl?: typeof fetch;
  authToken?: string;
  userSub?: string;
  userName?: string;
  userRole?: 'admin' | 'reviewer' | 'designer' | 'viewer';
}

export interface ViewerLayerState extends XcfLayerMeta {
  /** Effective runtime visibility bit currently uploaded to the 8 KiB Layer UBO. */
  runtimeVisible: boolean;
}

export interface ViewerSceneSummary {
  head: XcfSceneHeadMeta;
  layouts: XcfLayoutMeta[];
  layers: ViewerLayerState[];
  viewports: XcfViewportMeta[];
  mode?: XcfModeValue;
  tiles?: XcfTileMeta[];
  images?: XcfImageMeta[];
  counts: {
    lines: number;
    tris: number;
    texts: number;
    entities: number;
    clipVerts: number;
  };
}

export interface WorldCoords {
  x: number;
  y: number;
}

export interface ScreenRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface FlyToBboxOptions {
  durationMs?: number;
  padding?: number;
}

export interface TileStreamProgress {
  totalTiles: number;
  mountedTiles: number;
  inFlightTiles: number;
  pendingTiles: number;
}

export interface ThumbnailBitmapResult {
  width: number;
  height: number;
  bitmap: ImageBitmap | null;
  imageData: ImageData | { width: number; height: number; data: Uint8ClampedArray };
}

export interface RendererOptions {
  theme?: BackgroundTheme;
  showLineweight?: boolean;
  lineweightScale?: number;
  showText?: boolean;
  preserveDrawingBuffer?: boolean;
  loseContextOnDispose?: boolean;
  fontFamily?: string;
  sharedContext?: SharedGpuContext;
  resourcePool?: GpuResourcePool;
}

export const SNAP_MASK_ENDPOINT = 1 << 0;
export const SNAP_MASK_MIDPOINT = 1 << 1;
export const SNAP_MASK_CENTER = 1 << 2;
export const SNAP_MASK_QUADRANT = 1 << 3;
export const SNAP_MASK_INTERSECTION = 1 << 4;
export const SNAP_MASK_PERPENDICULAR = 1 << 5;
export const SNAP_MASK_NEAREST = 1 << 6;
export const SNAP_MASK_ALL = 0x7f;

export type SnapKindName =
  | 'endpoint'
  | 'midpoint'
  | 'center'
  | 'quadrant'
  | 'intersection'
  | 'perpendicular'
  | 'nearest';

export interface SnapSettings {
  enabled: boolean;
  mask: number;
  aperturePx: number;
}

export interface SnapQueryOptions {
  basePointWorld?: WorldCoords | null;
  lockedViewportId?: number | null;
  radiusWorld?: number;
  maskOverride?: number;
  ignoreEnabledFlag?: boolean;
  sceneKey?: string;
}

export interface SnapQueryResult {
  x: number;
  y: number;
  rteX: number;
  rteY: number;
  kind: SnapKindName;
  kindCode: number;
  slotId: number;
  entityIdx: number;
  layerId: number;
  viewportId: number;
  distRte: number;
}

export interface PickPrimitiveOptions {
  lockedViewportId?: number | null;
  radiusWorld?: number;
  sceneKey?: string;
}

export type PickPrimitiveResult =
  | {
      kind: 'segment';
      slotId: number;
      entityIdx: number;
      layerId: number;
      viewportId: number;
      distRte: number;
      p0Rte: [number, number];
      p1Rte: [number, number];
      p0World: [number, number];
      p1World: [number, number];
      flags: number;
    }
  | {
      kind: 'arc';
      slotId: number;
      entityIdx: number;
      layerId: number;
      viewportId: number;
      distRte: number;
      centerRte: [number, number];
      centerWorld: [number, number];
      radius: number;
      startAngleRad: number;
      sweepAngleRad: number;
      flags: number;
    }
  | {
      kind: 'ring';
      slotId: number;
      entityIdx: number;
      layerId: number;
      viewportId: number;
      distRte: number;
      area: number;
      perimeter: number;
      centroidRte: [number, number];
      centroidWorld: [number, number];
      bboxRte: [number, number, number, number];
      flags: number;
    };

export interface XCadViewerOptions extends RendererOptions {
  disableWorker?: boolean;
  sharedWorkerBridge?: SharedXcfWorkerBridge;
  client?: XCadClient;
  onPointerMove?: (coords: WorldCoords) => void;
  onCameraChange?: (zoomPercent: number) => void;
  onWindowZoomChange?: (rect: ScreenRect | null) => void;
  onToolChange?: (tool: ViewerTool) => void;
  onSceneLoaded?: (summary: ViewerSceneSummary) => void;
  onTileProgress?: (progress: TileStreamProgress) => void;
  onSnapResult?: (hit: SnapQueryResult | null) => void;
  onLayoutMetadataRefreshed?: (detail: DrawingDetailDto, layout: LayoutDto) => void;
  onCompareOverlayStateChange?: (state: CompareOverlayState) => void;
  onContextLost?: () => void;
  onContextRestored?: () => void;
}

export const MAX_OVERLAY_SHEETS = 4;

export type CompareOverlayMode = 'none' | 'diff' | 'overlay';

/** 2D similarity transform mapping Sheet B WCS coordinates into Sheet A WCS coordinates. */
export interface SheetAlignmentTransform {
  scale: number;
  rotationRad: number;
  translationWcs: [number, number];
}

export type InitialAlignmentReason =
  | 'matched-model-insunits'
  | 'paper-space'
  | 'unitless-or-unknown';

export interface InitialAlignmentResult {
  alignment: SheetAlignmentTransform;
  autoScaled: boolean;
  requiresManualRegistration: boolean;
  reason: InitialAlignmentReason;
}

export interface DiffVisibilityToggles {
  added: boolean;
  removed: boolean;
  unchanged: boolean;
}

export interface DiffPalette {
  addedRgba: [number, number, number, number];
  removedRgba: [number, number, number, number];
  unchangedRgba: [number, number, number, number];
}

export interface DiffHotspot {
  id: number;
  bboxWcs: [number, number, number, number];
  centerWcs: [number, number];
  cellCount: number;
  kind: 'added' | 'removed' | 'mixed';
}

export interface DiffCompareConfig {
  baseSceneKey: string;
  targetSceneKey: string;
  alignment: SheetAlignmentTransform;
  visibility: DiffVisibilityToggles;
  palette?: Partial<DiffPalette>;
  curtainEnabled: boolean;
  curtainX: number;
}

export interface OverlaySheetLayerConfig {
  sceneKey: string;
  visible: boolean;
  opacity: number;
  /** `[r, g, b, strength]` tint applied after `resolveSceneColor` (`strength = 0` keeps native colors). */
  tintRgba: [number, number, number, number];
  alignment: SheetAlignmentTransform;
}

export interface MultiOverlayConfig {
  sheets: OverlaySheetLayerConfig[];
}

export interface CompareVramBudgetAssessment {
  estimatedTotalBytes: number;
  budgetBytes: number;
  compareDprScale: number;
  dprFallbackApplied: boolean;
  canAddSheet: boolean;
  warning: string | null;
}

export interface CrossSheetSnapResult {
  targetHit: SnapQueryResult;
  alignedWorldA: [number, number];
}

export interface CompareOverlayState {
  mode: CompareOverlayMode;
  diff: DiffCompareConfig | null;
  overlay: MultiOverlayConfig | null;
  hotspots: DiffHotspot[];
  tilesSyncing: boolean;
  vramAssessment: CompareVramBudgetAssessment | null;
}
