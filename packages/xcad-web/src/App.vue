<script lang="ts">
import { normalizeEmbedOrigin } from '@xcad/sdk';
import type { ActiveAppView } from './components/AppTopbar.vue';

export interface ResolveInitialActiveViewOptions {
  search?: string | undefined;
  isEmbeddedFrame?: boolean | undefined;
  initialView?: ActiveAppView | undefined;
}

export function resolveInitialActiveView(
  options: ResolveInitialActiveViewOptions = {},
): ActiveAppView {
  if (options.initialView === 'library' || options.initialView === 'workbench') {
    return options.initialView;
  }

  const search =
    options.search ?? (typeof window !== 'undefined' ? (window.location?.search ?? '') : '');
  const params = new URLSearchParams(search);
  const viewParam = params.get('view')?.trim().toLowerCase();
  if (viewParam === 'library') {
    return 'library';
  }
  if (viewParam === 'workbench') {
    return 'workbench';
  }
  if ((params.get('docId')?.trim() ?? '').length > 0) {
    return 'workbench';
  }
  if (normalizeEmbedOrigin(params.get('parentOrigin')) !== null) {
    return 'workbench';
  }

  let embedded = options.isEmbeddedFrame;
  if (embedded === undefined && typeof window !== 'undefined') {
    try {
      embedded = window.self !== window.top;
    } catch {
      embedded = true;
    }
  }
  if (embedded) {
    return 'workbench';
  }

  return 'library';
}

export interface LegacyTopbarFeatures {
  compare: boolean;
  revisions: boolean;
}

export function resolveLegacyTopbarFeatures(search?: string): LegacyTopbarFeatures {
  const rawSearch =
    search ?? (typeof window !== 'undefined' ? (window.location?.search ?? '') : '');
  const params = new URLSearchParams(rawSearch);
  const tokens = (params.get('features') ?? '')
    .split(',')
    .map((t) => t.trim().toLowerCase())
    .filter(Boolean);
  return {
    compare: tokens.includes('compare'),
    revisions: tokens.includes('revisions'),
  };
}
</script>

<script setup lang="ts">
import {
  RiAddLine,
  RiCloseLine,
  RiErrorWarningLine,
  RiFileList2Line,
  RiFolderOpenLine,
  RiImageAddLine,
  RiShieldKeyholeLine,
} from '@remixicon/vue';
import {
  AnnotationConflictError,
  BookmarkManager,
  CollabRoomClient,
  DISPLAY_UNIT_MM,
  MAX_OVERLAY_SHEETS,
  MarkupSessionManager,
  MeasurementSessionStore,
  SDK_VERSION,
  SNAP_MASK_ALL,
  STAMP_PRESETS,
  SharedXcfWorkerBridge,
  XCadClient,
  XCadEmbedBridge,
  XCadViewer,
  buildMarkupParams,
  captureAnnotationProblemSnapshot,
  composeAlignmentWorld,
  computeDynamicCloudChordLen,
  computeDynamicWorldTextHeight,
  computeUnionExtentsWcs,
  createIdentityAlignment,
  createLocalAnnotation,
  cropCanvasesForBboxToPng,
  evaluateThreePointArcDraft,
  invertAlignmentTransform,
  invertAlignmentWorld,
  isReviewLeaderV2Params,
  makeMeasureSpaceKey,
  makeSceneKey,
  resolveSpaceSourceMm,
  type AnnotationAttachment,
  type AnnotationItem,
  type BackgroundTheme,
  type BookmarkItem,
  type CadCamera,
  type CaptureViewportOptions,
  type CollabAnnotationEvent,
  type CollabConnectionState,
  type CollabCursorEvent,
  type CollabGripDragEvent,
  type CollabPresenceUser,
  type CollabRevisionUploadedEvent,
  type CompanionImageUpload,
  type CompareOverlayMode,
  type CompareOverlayState,
  type DiffHotspot,
  type DiffVisibilityToggles,
  type DrawingDetailDto,
  type DrawingSummaryDto,
  type EmbedBridgeHandlers,
  type EvaluatedMeasurement,
  type HealthStatus,
  type LayoutDto,
  type MarkupAnchor,
  type MarkupKind,
  type MarkupReviewRegionShape,
  type MarkupSemanticColor,
  type MarkupStatus,
  type MarkupStrokeWidth,
  type MarkupStyle,
  type MarkupTextBorderStyle,
  type MeasureDisplayUnit,
  type MeasureSceneUnitMeta,
  type MeasureSpaceDescriptor,
  type MeasureToolKind,
  type MeasurementRecord,
  ALL_WORKBENCH_CAPABILITIES,
  LAYOUT_FLAG_UCSICON_OFF,
  type MeasurementRecordInput,
  type OverlaySheetLayerConfig,
  type RevisionSummaryDto,
  type ScreenRect,
  type SheetAlignmentTransform,
  type SnapQueryResult,
  type StampPresetId,
  type TextSearchMatch,
  type ThumbnailBitmapResult,
  type TileStreamProgress,
  type UploadDrawingOptions,
  type ViewerLayerState,
  type ViewerSceneSummary,
  type ViewerTool,
  type WatermarkConfig,
  type WorldCoords,
  type XCadCapability,
} from '@xcad/sdk';
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue';
import AppBottomTelemetryBar from './components/AppBottomTelemetryBar.vue';
import { createLeadingTrailingRafCoalescer } from './pointer-telemetry-coalescer';
import AppLeftToolRail from './components/AppLeftToolRail.vue';
import AppTopbar from './components/AppTopbar.vue';
import BookmarkPanel from './components/BookmarkPanel.vue';
import CanvasContextMenu from './components/CanvasContextMenu.vue';
import ClearMarkupsConfirmDialog from './components/ClearMarkupsConfirmDialog.vue';
import CompareCurtainHandle from './components/CompareCurtainHandle.vue';
import CompareOverlayPanel, {
  type OverlaySheetUiEntry,
} from './components/CompareOverlayPanel.vue';
import CompareSubToolbar from './components/CompareSubToolbar.vue';
import DisplaySettingsPanel, { type ThemePreference } from './components/DisplaySettingsPanel.vue';
import DrawingLibraryView from './components/DrawingLibraryView.vue';
import LayerPanel from './components/LayerPanel.vue';
import LayoutPanel from './components/LayoutPanel.vue';
import MarkupCanvasOverlay, {
  type InlineMarkupTextEditorState,
} from './components/MarkupCanvasOverlay.vue';
import MarkupListPanel, { type MarkupListFilterState } from './components/MarkupListPanel.vue';
import MarkupSelectionCapsule from './components/MarkupSelectionCapsule.vue';
import MarkupToolSubPanel from './components/MarkupToolSubPanel.vue';
import MeasureCalibrationDialog from './components/MeasureCalibrationDialog.vue';
import MeasureCanvasOverlay from './components/MeasureCanvasOverlay.vue';
import MeasureLedgerPanel from './components/MeasureLedgerPanel.vue';
import MeasureSelectionCapsule from './components/MeasureSelectionCapsule.vue';
import MeasureToolSubPanel from './components/MeasureToolSubPanel.vue';
import MinimapOverlay from './components/MinimapOverlay.vue';
import PrintExportDialog, {
  type PrintExportPreviewResult,
  type PrintExportRequest,
} from './components/PrintExportDialog.vue';
import RevisionHistoryPopover from './components/RevisionHistoryPopover.vue';
import TextSearchPanel from './components/TextSearchPanel.vue';
import UcsIconOverlay from './components/UcsIconOverlay.vue';
import UploadDrawingDialog, {
  type ConfirmedUploadedDrawing,
  type UpdateVersionTargetDrawing,
  type UploadFileOutcome,
  type UploadFileProgressOptions,
} from './components/UploadDrawingDialog.vue';
import WorkbenchLoadingCard from './components/WorkbenchLoadingCard.vue';
import XCadLogo from './components/XCadLogo.vue';
import { Button, IconButton } from './components/ui/button';
import { Dialog } from './components/ui/dialog';
import { Input } from './components/ui/input';
import {
  drawRegistrationAnchors,
  resolveSheetTintRgba,
  resolveThemeDiffPalette,
  type CompareSheetOption,
  type RegistrationWizardState,
} from './compare-overlay-ui';
import {
  MAX_MULTIPART_BODY_BUDGET_BYTES,
  chunkCompanionImageUploads,
  partitionUploadFilesWithSniff,
} from './file-grouping';
import {
  acquireDemoIdentitySlot,
  type DemoIdentityLeaseHandle,
} from './lib/demo-identity-slot';
import {
  mergeLibraryDrawings,
  pickPreferredThumbnailLayout,
  resolveLibraryThumbnailSrc,
  type DrawingDetailWithSize,
  type DrawingSummaryWithSize,
  type LibraryDrawingItem,
} from './lib/drawing-library-store';
import { hasOpenModalDialog, isEditableEventTarget } from './lib/utils';
import {
  computeMeasureSelectionCapsulePosition,
  computeMeasurementFocusRteBbox,
  drawMeasurementOverlay,
  formatEvaluatedPrimary,
  formatMeasureSpaceBadge,
  type MeasureArcDraftGeometry,
  type MeasureDraftOverlayState,
  type TwoPointScalePopoverState,
} from './measure-overlay';
import {
  MARKUP_COLOR_TOKENS,
  MARKUP_KIND_LABELS,
  computeMarkupTextBoxWcs,
  drawMarkupOverlay,
  pickPeerColorKey,
  shouldConsumePostCloudCloseClick,
  type CloudClickCloseState,
  type MarkupDraftOverlay,
  type RemoteCursorState,
  type RemoteGripGhostState,
} from './markup-overlay';
import { computeMatchFocusRteBbox, drawSearchHighlights } from './search-highlight';
import { SnapshotBlobLruCache } from './snapshot-blob-cache';
import { SNAP_KIND_LABELS, SNAP_MASK_RECOMMENDED, drawSnapReticle } from './snap-overlay';
import {
  buildSsoRedirectTarget,
  clearExpectedSsoState,
  clearPendingOidcLogin,
  clearStoredSsoToken,
  consumeStandaloneSsoHash,
  describeSsoGateCopy,
  isStandaloneSsoEligible,
  isUnauthorizedHttpError,
  navigateSso,
  readStoredSsoToken,
  writeExpectedSsoState,
  writePendingOidcLogin,
  type StandaloneSsoConfig,
  type StandaloneSsoStatus,
} from './sso-auth';

const THEME_STORAGE_KEY = 'xcad-color-scheme';
const THUMB_WIDTH = 256;
const THUMB_HEIGHT = 192;
const UPLOAD_THUMB_WIDTH = 320;
const UPLOAD_THUMB_HEIGHT = 200;

const props = defineProps<{
  client?: XCadClient;
  apiBaseUrl?: string;
  initialView?: ActiveAppView;
}>();

function resolveDefaultBaseUrl(): string {
  if (props.apiBaseUrl !== undefined) return props.apiBaseUrl;
  const envUrl = import.meta.env.VITE_XCAD_API_BASE as string | undefined;
  if (envUrl) return envUrl;
  if (typeof window !== 'undefined' && /^https?:$/i.test(window.location.protocol)) {
    return '';
  }
  return 'http://127.0.0.1:8090';
}

const ownedClient = !props.client;
const client = props.client ?? new XCadClient({ baseUrl: resolveDefaultBaseUrl() });

const canvasRef = ref<HTMLCanvasElement | null>(null);
const markupOverlayRef = ref<InstanceType<typeof MarkupCanvasOverlay> | null>(null);
const searchOverlayCanvasRef = ref<HTMLCanvasElement | null>(null);
const snapOverlayCanvasRef = ref<HTMLCanvasElement | null>(null);
const registrationOverlayCanvasRef = ref<HTMLCanvasElement | null>(null);
const watermarkOverlayCanvasRef = ref<HTMLCanvasElement | null>(null);
const fileInputRef = ref<HTMLInputElement | null>(null);
const revisionFileInputRef = ref<HTMLInputElement | null>(null);
const companionFileInputRef = ref<HTMLInputElement | null>(null);
const snapshotBlobCache = new SnapshotBlobLruCache(32);
let viewer: XCadViewer | null = null;
let collabClient: CollabRoomClient | null = null;
let embedBridge: XCadEmbedBridge | null = null;

// B-17 dynamic diagonal watermark & O-02/O-04 print/export state (M4d)
const watermarkEnabled = ref<boolean>(false);
const watermarkEnforced = ref<boolean>(false);
const watermarkOpacity = ref<number>(0.16);
const watermarkAngleDeg = ref<number>(-28);
const embedAllowedOrigins = ref<string[]>([]);
const standaloneSsoEligible = ref<boolean>(false);
const ssoConfig = ref<StandaloneSsoConfig>({
  ssoMode: null,
  ssoLoginUrl: null,
  ssoLogoutUrl: null,
});
const ssoStatus = ref<StandaloneSsoStatus>(null);
const hasStandaloneSsoSession = ref<boolean>(false);
let ssoRedirectTriggered = false;
let standaloneSsoTokenLoadedOnMount = false;

const standaloneSsoGateCopy = computed(() =>
  ssoStatus.value
    ? describeSsoGateCopy(ssoStatus.value, Boolean(ssoConfig.value.ssoLoginUrl))
    : null,
);

const showStandaloneSsoGate = computed<boolean>(
  () =>
    standaloneSsoEligible.value &&
    authMode.value === 'bearer' &&
    Boolean(standaloneSsoGateCopy.value),
);

function triggerStandaloneSsoRedirect(): boolean {
  const loginUrl = ssoConfig.value.ssoLoginUrl;
  if (!loginUrl || typeof window === 'undefined' || !window.location) return false;
  if (ssoRedirectTriggered) return true;
  ssoRedirectTriggered = true;
  const target = buildSsoRedirectTarget(
    { ssoMode: ssoConfig.value.ssoMode, ssoLoginUrl: loginUrl },
    {
      origin: window.location.origin,
      pathname: window.location.pathname || '/',
      search: window.location.search || '',
    },
  );
  if (target.expectedState) {
    writeExpectedSsoState(target.expectedState);
    clearPendingOidcLogin();
  } else if (target.pendingOidcState) {
    clearExpectedSsoState();
    writePendingOidcLogin(target.pendingOidcState);
  } else {
    clearExpectedSsoState();
    clearPendingOidcLogin();
  }
  navigateSso(target.url);
  return true;
}

function handleStandaloneBearerUnauthorized(): boolean {
  if (!standaloneSsoEligible.value || authMode.value !== 'bearer') return false;
  clearStoredSsoToken();
  if (!client.isDisposed() && typeof client.setAuthToken === 'function') {
    client.setAuthToken(undefined);
  }
  collabClient?.disconnect();
  hasStandaloneSsoSession.value = false;
  sessionCapabilities.value = new Set();
  libraryLoadError.value = null;
  errorMessage.value = null;
  if (
    ssoStatus.value?.kind !== 'error' &&
    ssoStatus.value?.kind !== 'logged-out' &&
    ssoConfig.value.ssoLoginUrl
  ) {
    return triggerStandaloneSsoRedirect();
  }
  if (!ssoStatus.value) {
    ssoStatus.value = { kind: 'auth-required' };
  }
  return true;
}

function handleRetryStandaloneSso(): void {
  ssoStatus.value = null;
  ssoRedirectTriggered = false;
  clearStoredSsoToken();
  triggerStandaloneSsoRedirect();
}

async function handleStandaloneSsoLogout(): Promise<void> {
  ssoStatus.value = { kind: 'logged-out' };
  clearStoredSsoToken();
  clearExpectedSsoState();
  clearPendingOidcLogin();
  if (!client.isDisposed() && typeof client.setAuthToken === 'function') {
    client.setAuthToken(undefined);
  }
  collabClient?.dispose();
  collabClient = null;
  hasStandaloneSsoSession.value = false;
  sessionCapabilities.value = new Set();
  embedSessionEpoch += 1;
  embedSessionKey.value += 1;
  loadRequestSeq += 1;
  clearLoadingProgress();
  serverDrawingSummaries.value = [];
  knownFileSizeByDocId.value = {};
  clearAllPersistedThumbnails();
  errorMessage.value = null;
  libraryLoadError.value = null;
  if (drawings.value.length > 0) {
    const openIds = drawings.value.map((d) => d.docId);
    for (const openId of openIds) {
      await closeDrawing(openId);
    }
  }
  const logoutUrl = ssoConfig.value.ssoLogoutUrl;
  if (logoutUrl) {
    navigateSso(logoutUrl);
    return;
  }
}
const printDialogOpen = ref<boolean>(false);
const printWindowCropBbox = ref<readonly [number, number, number, number] | null>(null);
const printCropActive = ref<boolean>(false);
const printCropRect = ref<ScreenRect | null>(null);
let printCropPointerId: number | null = null;
let printCropStartX = 0;
let printCropStartY = 0;
let fallbackSearchBridge: SharedXcfWorkerBridge | null = null;
let driftPollTimer: ReturnType<typeof setTimeout> | null = null;
let driftPollAttempts = 0;
let loadRequestSeq = 0;
let inFlightLayoutSwitchReqId: number | null = null;
let searchRequestSeq = 0;
let compareRequestSeq = 0;
let pendingCompareFileOpen = false;
let compareUploadIntentSeq = 0;
let thumbCanvas: HTMLCanvasElement | null = null;
let dragEnterDepth = 0;
let isPointerInCanvas = false;
let lastPointerScreen: { x: number; y: number } | null = null;
let lastCompletedSearchKey = '';

// Diagnostics & runtime status
const wasmHandshake = ref<string>('检测中');
const wasmReady = ref<boolean>(false);
const wasmError = ref<string | null>(null);
const serverHealth = ref<HealthStatus | null>(null);
const serverError = ref<string | null>(null);
const webglError = ref<string | null>(null);
const errorMessage = ref<string | null>(null);
const isLoadingDrawing = ref<boolean>(false);
const DEFAULT_LOADING_TITLE = '正在加载图纸…';
const DEFAULT_LOADING_STAGE_CAPTION = '服务端正在按需矢量化布局图元';
const STREAMING_LOADING_STAGE_CAPTION = '正在流式传输几何图元块';
const DECODE_LOADING_STAGE_CAPTION = '正在构建 WebGL2 几何缓冲与捕捉索引';
const DEFAULT_LOADING_TELEMETRY = 'TTFB 等待';
const loadingStageTitle = ref<string>(DEFAULT_LOADING_TITLE);
const loadingProgressPct = ref<number | null>(null);
const loadingStageCaption = ref<string>(DEFAULT_LOADING_STAGE_CAPTION);
const loadingTelemetryText = ref<string>(DEFAULT_LOADING_TELEMETRY);
let loadingOwnerReqId: number | null = null;

function formatLoadingTransferMb(loadedBytes: number, totalBytes: number | null): string {
  const safeLoaded = Math.max(0, Number.isFinite(loadedBytes) ? loadedBytes : 0);
  const loadedMb = (safeLoaded / 1_048_576).toFixed(1);
  if (totalBytes !== null && Number.isFinite(totalBytes) && totalBytes > 0) {
    const totalMb = (totalBytes / 1_048_576).toFixed(1);
    return `${loadedMb} / ${totalMb} MB`;
  }
  return safeLoaded > 0 ? `${loadedMb} MB` : DEFAULT_LOADING_TELEMETRY;
}

function beginLoadingProgress(
  title: string,
  caption = DEFAULT_LOADING_STAGE_CAPTION,
  telemetry = DEFAULT_LOADING_TELEMETRY,
): void {
  loadingStageTitle.value = title;
  loadingProgressPct.value = null;
  loadingStageCaption.value = caption;
  loadingTelemetryText.value = telemetry;
}

function resetLoadingProgress(): void {
  loadingStageTitle.value = DEFAULT_LOADING_TITLE;
  loadingProgressPct.value = null;
  loadingStageCaption.value = DEFAULT_LOADING_STAGE_CAPTION;
  loadingTelemetryText.value = DEFAULT_LOADING_TELEMETRY;
}

function startLoadingForRequest(
  reqId: number,
  title: string,
  caption = DEFAULT_LOADING_STAGE_CAPTION,
  telemetry = DEFAULT_LOADING_TELEMETRY,
): void {
  loadingOwnerReqId = reqId;
  beginLoadingProgress(title, caption, telemetry);
  isLoadingDrawing.value = true;
}

function clearLoadingProgress(expectedOwnerReqId?: number): void {
  if (expectedOwnerReqId !== undefined && loadingOwnerReqId !== expectedOwnerReqId) {
    return;
  }
  loadingOwnerReqId = null;
  isLoadingDrawing.value = false;
  resetLoadingProgress();
}

function isLayoutSceneCached(docId: string, layoutId: string): boolean {
  return Boolean(
    viewer && !viewer.isDisposed() && loadedSceneKeys.has(makeSceneKey(docId, layoutId)),
  );
}
const isDragOver = ref<boolean>(false);

// Drawings, layouts, layers, multi-scene caches
const drawings = ref<DrawingDetailDto[]>([]);
const activeDocId = ref<string | null>(null);
const activeLayoutId = ref<string | null>(null);
const layers = ref<ViewerLayerState[]>([]);
const sceneSummary = ref<ViewerSceneSummary | null>(null);
const tileProgress = ref<TileStreamProgress | null>(null);
const companionTargetDocId = ref<string | null>(null);

const docLastLayoutMap = new Map<string, string>();
const revisionsByDocId = new Map<string, Map<string, DrawingDetailDto>>();
const revisionsCacheVersion = ref<number>(0);
const revisionSummariesByDocId = ref<Record<string, RevisionSummaryDto[]>>({});
const revisionHistoryOpen = ref<boolean>(false);
const revisionListLoading = ref<boolean>(false);
const loadedSceneKeys = new Set<string>();
const sceneExtentsByKey = new Map<string, [number, number, number, number]>();
const searchIndexLoadedKeys = new Set<string>();
const inFlightSearchLoads = new Map<string, Promise<boolean>>();
const completedThumbnailScenes = new Set<string>();
const closedDocIds = new Set<string>();
const thumbnailsBySceneKey = ref<Record<string, string>>({});
const persistedThumbnailsByDocId = ref<Record<string, string>>({});
const persistedThumbnailSourceUrlByDocId = new Map<string, string>();
const persistedThumbnailObjectUrls = new Set<string>();
const inFlightPersistedThumbnailUrls = new Map<string, string>();
const stagedUploadedThumbUrlByDocId = new Map<string, string>();
let offscreenThumbSeq = 0;
let offscreenThumbChain: Promise<void> = Promise.resolve();

// UI overlays & display parameters
const activeView = ref<ActiveAppView>(
  resolveInitialActiveView({ initialView: props.initialView }),
);
watch(activeView, () => {
  if (settingsOpen.value) {
    settingsOpen.value = false;
  }
});
const serverDrawingSummaries = ref<DrawingSummaryWithSize[]>([]);
const knownFileSizeByDocId = ref<Record<string, number>>({});
const libraryLoading = ref<boolean>(false);
const libraryLoadError = ref<string | null>(null);
const libraryOpeningDocId = ref<string | null>(null);
let libraryOpeningReqId: number | null = null;
const uploadDialogOpen = ref<boolean>(false);
const uploadTargetDrawing = ref<UpdateVersionTargetDrawing | null>(null);
const pendingUploadDialogFiles = ref<File[]>([]);
const annotationCountByDocId = ref<Record<string, number>>({});
let annotationCountGlobalSeq = 0;
const annotationCountLatestSeqByDocId = new Map<string, number>();
const annotationCountActiveSeqByDocId = new Map<string, number>();
const annotationCountPendingByDocId = new Set<string>();
const annotationCountQueue: string[] = [];
const annotationCountQueuedSet = new Set<string>();
let activeAnnotationCountWorkers = 0;
const MAX_ANNOTATION_COUNT_WORKERS = 3;
let libraryFetchSeq = 0;
let embedSessionEpoch = 0;
let embedAuthTransitionPromise: Promise<void> | null = null;
let uploadDialogSessionEpoch = 0;
let activeUploadSessionDeleter:
  | ((docId: string, signal?: AbortSignal, rollbackToken?: string) => Promise<void>)
  | null = null;
let activeRevisionRollbackDeleter:
  | ((
      docId: string,
      revId: string,
      signal?: AbortSignal,
      rollbackToken?: string,
    ) => Promise<void>)
  | null = null;
const stagedDocDeleterByDocId = new Map<string, (docId: string) => Promise<void>>();
const stagedRevDeleterByKey = new Map<string, (docId: string, revId: string) => Promise<void>>();
const stagedRevisionThumbBlobByKey = new Map<string, Blob>();
const stagedFileSizeByDocRevKey = new Map<string, number>();

type XCadClientWithRevisionCompat = XCadClient & {
  uploadRevision?: (
    docId: string,
    cadFile: Blob,
    cadFilename?: string,
    companionImages?: readonly CompanionImageUpload[],
    options?: UploadDrawingOptions,
  ) => Promise<DrawingDetailWithSize>;
  deleteRevision?: (
    docId: string,
    revId: string,
    signal?: AbortSignal,
    rollbackToken?: string,
  ) => Promise<void>;
  createRevisionRollbackDeleter?: () => (
    docId: string,
    revId: string,
    signal?: AbortSignal,
    rollbackToken?: string,
  ) => Promise<void>;
};

function makeDocRevKey(docId: string, revId: string | null | undefined): string {
  return `${docId}\u0000${revId ?? ''}`;
}

function recordKnownFileSize(docId: string, bytes: number | null | undefined): void {
  if (!docId || typeof bytes !== 'number' || !Number.isFinite(bytes) || bytes <= 0) return;
  knownFileSizeByDocId.value = {
    ...knownFileSizeByDocId.value,
    [docId]: Math.floor(bytes),
  };
}
const embedSessionKey = ref<number>(0);
let viewNavSeq = 0;
type ActiveWorkbenchPanel =
  | 'markup'
  | 'measure'
  | 'display'
  | 'layouts'
  | 'layers'
  | 'compare'
  | null;

type ActiveLeftOverlay = 'search' | 'bookmarks' | null;

const activeWorkbenchPanel = ref<ActiveWorkbenchPanel>(null);
const activeLeftOverlay = ref<ActiveLeftOverlay>(null);
const identityPopoverOpen = ref<boolean>(false);

const NON_MODE_WORKBENCH_PANELS = new Set<Exclude<ActiveWorkbenchPanel, null>>([
  'layouts',
  'layers',
  'display',
]);

function handleUpdateIdentityPopoverOpen(open: boolean): void {
  identityPopoverOpen.value = open;
  if (open) {
    activeWorkbenchPanel.value = null;
    if (isNarrowMobile.value) {
      activeLeftOverlay.value = null;
      if (snapPopoverOpen.value) {
        cancelDeferredDisplacedRestore();
        mobileDisplacedPanel.value = null;
        snapPopoverOpen.value = false;
      }
    }
  } else if (activeWorkbenchPanel.value === null && !isNarrowMobile.value) {
    activeWorkbenchPanel.value =
      measureActive.value && measureLedgerPreferredOpen.value
        ? 'measure'
        : markupActive.value && markupLedgerPreferredOpen.value
          ? 'markup'
          : null;
  }
}

function makePanelFlag(panel: Exclude<ActiveWorkbenchPanel, null>) {
  return computed<boolean>({
    get: () => activeWorkbenchPanel.value === panel,
    set: (open: boolean) => {
      if (open) {
        identityPopoverOpen.value = false;
        activeWorkbenchPanel.value = panel;
        if (isNarrowMobile.value) {
          activeLeftOverlay.value = null;
        }
      } else if (activeWorkbenchPanel.value === panel) {
        if (NON_MODE_WORKBENCH_PANELS.has(panel)) {
          activeWorkbenchPanel.value =
            measureActive.value && measureLedgerPreferredOpen.value
              ? 'measure'
              : markupActive.value && markupLedgerPreferredOpen.value
                ? 'markup'
                : null;
        } else {
          activeWorkbenchPanel.value = null;
        }
      }
    },
  });
}

function makeLeftOverlayFlag(overlay: Exclude<ActiveLeftOverlay, null>) {
  return computed<boolean>({
    get: () => activeLeftOverlay.value === overlay,
    set: (open: boolean) => {
      if (open) {
        activeLeftOverlay.value = overlay;
        if (isNarrowMobile.value) {
          if (activeWorkbenchPanel.value !== null) {
            activeWorkbenchPanel.value = null;
          }
          if (identityPopoverOpen.value) {
            identityPopoverOpen.value = false;
          }
        }
      } else if (activeLeftOverlay.value === overlay) {
        activeLeftOverlay.value = null;
      }
    },
  });
}

const layoutPanelOpen = makePanelFlag('layouts');
const layerPanelOpen = makePanelFlag('layers');
const settingsOpen = makePanelFlag('display');
const legacyTopbarFeatures = resolveLegacyTopbarFeatures();
const searchPanelOpen = makeLeftOverlayFlag('search');
const snapPopoverOpen = ref<boolean>(false);
const isNarrowMobile = ref<boolean>(
  typeof window !== 'undefined' ? window.innerWidth < 776 : false,
);
const bookmarkPanelOpen = makeLeftOverlayFlag('bookmarks');
const markupListOpen = makePanelFlag('markup');
const measureLedgerOpen = makePanelFlag('measure');
const comparePanelOpen = makePanelFlag('compare');
const activeTool = ref<ViewerTool>('pan');
const isFullscreen = ref<boolean>(false);
const DISPLAY_SETTINGS_STORAGE_KEY = 'xcad-display-settings-v1';

interface PersistedDisplaySettings {
  showLineweight: boolean;
  showMinimap: boolean;
  showUcsIcon: boolean;
}

function loadPersistedDisplaySettings(): PersistedDisplaySettings {
  const defaults: PersistedDisplaySettings = {
    showLineweight: true,
    showMinimap: true,
    showUcsIcon: true,
  };
  try {
    if (typeof window === 'undefined' || !window.localStorage) return defaults;
    const raw = window.localStorage.getItem(DISPLAY_SETTINGS_STORAGE_KEY);
    if (!raw) return defaults;
    const parsed = JSON.parse(raw) as Record<string, unknown>;
    if (!parsed || typeof parsed !== 'object') return defaults;
    return {
      showLineweight:
        typeof parsed.showLineweight === 'boolean'
          ? parsed.showLineweight
          : defaults.showLineweight,
      showMinimap:
        typeof parsed.showMinimap === 'boolean' ? parsed.showMinimap : defaults.showMinimap,
      showUcsIcon:
        typeof parsed.showUcsIcon === 'boolean' ? parsed.showUcsIcon : defaults.showUcsIcon,
    };
  } catch {
    return defaults;
  }
}

const initialDisplaySettings = loadPersistedDisplaySettings();
const showLineweight = ref<boolean>(initialDisplaySettings.showLineweight);
const lineweightScale = ref<number>(1.0);
const showText = ref<boolean>(true);
const showMinimap = ref<boolean>(initialDisplaySettings.showMinimap);
const showUcsIcon = ref<boolean>(initialDisplaySettings.showUcsIcon);
const viewRotationDeg = ref<number>(0);
const docViewRotationDegMap = new Map<string, number>();

watch([showLineweight, showMinimap, showUcsIcon], ([lw, minimap, ucs]) => {
  try {
    if (typeof window !== 'undefined' && window.localStorage) {
      window.localStorage.setItem(
        DISPLAY_SETTINGS_STORAGE_KEY,
        JSON.stringify({ showLineweight: lw, showMinimap: minimap, showUcsIcon: ucs }),
      );
    }
  } catch {
    // Ignore storage quota / private-browsing errors cleanly
  }
});
const windowZoomRect = ref<ScreenRect | null>(null);
const contextMenu = ref<{ open: boolean; x: number; y: number }>({ open: false, x: 0, y: 0 });

// Search state (B-12)
const searchQuery = ref<string>('');
const searchCaseSensitive = ref<boolean>(false);
const searchLoadingIndex = ref<boolean>(false);
const searchRunning = ref<boolean>(false);
const searchIndexError = ref<string | null>(null);
const searchResults = ref<TextSearchMatch[]>([]);
const activeSearchIndex = ref<number>(-1);
const highlightDrawCount = ref<number>(0);

// Telemetry & camera sync for Minimap + Search Highlights + OSnap (M3b)
const pointerWorld = ref<WorldCoords | null>(null);
const zoomPercent = ref<number>(100);
const sceneExtents = ref<[number, number, number, number] | null>(null);
const cameraViewBounds = ref<[number, number, number, number] | null>(null);

// 7-level OSnap state (M3b)
const OSNAP_SETTINGS_STORAGE_KEY = 'xcad-osnap-settings-v1';

interface PersistedOsnapSettings {
  enabled: boolean;
  mask: number;
  aperturePx: number;
}

function loadPersistedOsnapSettings(): PersistedOsnapSettings {
  const defaults: PersistedOsnapSettings = {
    enabled: true,
    mask: SNAP_MASK_RECOMMENDED,
    aperturePx: 12,
  };
  try {
    if (typeof window === 'undefined' || !window.localStorage) return defaults;
    const raw = window.localStorage.getItem(OSNAP_SETTINGS_STORAGE_KEY);
    if (!raw) return defaults;
    const parsed = JSON.parse(raw) as Record<string, unknown>;
    if (!parsed || typeof parsed !== 'object') return defaults;
    const enabled = typeof parsed.enabled === 'boolean' ? parsed.enabled : defaults.enabled;
    const mask =
      typeof parsed.mask === 'number' && Number.isInteger(parsed.mask)
        ? parsed.mask & SNAP_MASK_ALL
        : defaults.mask;
    const aperturePx =
      typeof parsed.aperturePx === 'number' && Number.isFinite(parsed.aperturePx)
        ? Math.max(6, Math.min(24, Math.round(parsed.aperturePx)))
        : defaults.aperturePx;
    return { enabled, mask, aperturePx };
  } catch {
    return defaults;
  }
}

const initialOsnapSettings = loadPersistedOsnapSettings();
const snapEnabled = ref<boolean>(initialOsnapSettings.enabled);
const snapMask = ref<number>(initialOsnapSettings.mask);
const snapAperturePx = ref<number>(initialOsnapSettings.aperturePx);

watch([snapEnabled, snapMask, snapAperturePx], ([enabled, mask, aperturePx]) => {
  try {
    if (typeof window !== 'undefined' && window.localStorage) {
      window.localStorage.setItem(
        OSNAP_SETTINGS_STORAGE_KEY,
        JSON.stringify({ enabled, mask, aperturePx }),
      );
    }
  } catch {
    // Ignore storage quota / private-browsing errors cleanly
  }
});
const activeSnapResult = ref<SnapQueryResult | null>(null);
const snapBasePoint = ref<WorldCoords | null>(null);
const snapBaseSpace = ref<MeasureSpaceDescriptor | null>(null);

function setSnapBase(pt: WorldCoords | null, space: MeasureSpaceDescriptor | null = null): void {
  snapBasePoint.value = pt;
  snapBaseSpace.value = pt ? space : null;
}

// Precision measurement state (M3c: M-01..M-08)
const DEFAULT_MODEL_SPACE: MeasureSpaceDescriptor = {
  kind: 'model',
  spaceCode: -1,
  viewportId: null,
  viewportScale: 1,
  linearScale: 1,
  isTilted3dProjection: false,
};
const DEFAULT_PAPER_SPACE: MeasureSpaceDescriptor = {
  kind: 'paper',
  spaceCode: 0,
  viewportId: 0,
  viewportScale: 1,
  linearScale: 1,
  isTilted3dProjection: false,
};
const measureStore = new MeasurementSessionStore();
const markupManager = new MarkupSessionManager();
const bookmarkManager = new BookmarkManager();
const markupVersion = ref<number>(0);
const bookmarkVersion = ref<number>(0);
const markupActive = ref<boolean>(false);
const markupSubPanelOpen = ref<boolean>(false);
const markupLedgerPreferredOpen = ref<boolean>(false);
const markupKind = ref<MarkupKind>('rev-cloud-poly');
const markupColor = ref<MarkupSemanticColor>('red');
const markupLineWidth = ref<MarkupStrokeWidth>(2);
const markupReviewShape = ref<MarkupReviewRegionShape>('rect-cloud');
const markupReviewBorderStyle = ref<MarkupTextBorderStyle>('all-border');
const markupReviewTextColor = ref<MarkupSemanticColor>('contrast');
const markupTextBordered = false;
const stampPickerOpen = ref<boolean>(false);
const stampPreset = ref<StampPresetId>('urgent');
const stampCustomTitle = ref<string>('审图复核');
const stampCustomAuthor = ref<string>('审图员');
const stampCustomDate = ref<string>(new Date().toISOString().slice(0, 10));
const markupsVisible = ref<boolean>(true);
const selectedMarkupId = ref<string | null>(null);
const clearMarkupsDialogOpen = ref<boolean>(false);
const authMode = ref<'open' | 'bearer' | string>('open');
const sessionCapabilities = ref<ReadonlySet<XCadCapability>>(new Set(ALL_WORKBENCH_CAPABILITIES));
const reviewerRoleLabel = ref<string | null>(null);
const reviewerName = ref<string>('演示用户 1');
const reviewerSub = ref<string>('demo-user-1');
const reviewerAvatarText = ref<string | null>('1');
let demoSlotHandle: DemoIdentityLeaseHandle | null = null;
let installedDemoHeadersOnClient = false;
let callerConfiguredIdentityOnMount = false;
const collabConnectionState = ref<CollabConnectionState>('disconnected');
const collabPeers = ref<CollabPresenceUser[]>([]);
const collabVersion = ref<number>(0);
const remoteCursorsMap = new Map<string, RemoteCursorState>();
const remoteGripGhostsMap = new Map<string, RemoteGripGhostState>();

const remoteCursorsList = computed<RemoteCursorState[]>(() => {
  void collabVersion.value;
  return Array.from(remoteCursorsMap.values());
});

const remoteGripGhostsList = computed<RemoteGripGhostState[]>(() => {
  void collabVersion.value;
  return Array.from(remoteGripGhostsMap.values());
});

type ConflictPendingPatch = {
  geometry?: { params: number[] };
  contentText?: string;
  style?: MarkupStyle;
  status?: MarkupStatus;
  severity?: AnnotationItem['severity'];
  assignee?: string;
};

type ConflictPendingAction =
  | {
      kind: 'patch';
      patch: ConflictPendingPatch;
    }
  | {
      kind: 'reply';
      body: string;
      statusTransition?: MarkupStatus | null;
      onSuccess?: () => void;
    };

interface ConflictBannerState {
  docId: string;
  layoutName: string;
  annotationId: string;
  message: string;
  conflictingFields: string[];
  deleted: boolean;
  latest: AnnotationItem;
  pendingAction: ConflictPendingAction | null;
  localSummary: string;
  remoteSummary: string;
}

const conflictBanner = ref<ConflictBannerState | null>(null);
interface PendingReviewRegionState {
  shape: MarkupReviewRegionShape;
  points: Array<[number, number]>;
  chordLen: number;
  worldUnitScale: number;
  closed: boolean;
  colorKey: MarkupSemanticColor;
  anchor: MarkupAnchor;
  style: MarkupStyle;
}

const STITCH_MARKUP_UI_KINDS = new Set<MarkupKind>([
  'freehand',
  'arrow',
  'text',
  'rev-cloud-poly',
  'photo-pin',
  'leader-arrow',
  'line',
  'rect',
  'ellipse',
  'rev-cloud-leader',
  'stamp',
]);

const markupDraftPointsWcs = ref<Array<[number, number]>>([]);
const markupDraftAnchor = ref<MarkupAnchor | null>(null);
const markupCursorWorld = ref<[number, number] | null>(null);
const markupCloudDragPointsWcs = ref<Array<[number, number]>>([]);
const markupPendingReviewRegion = ref<PendingReviewRegionState | null>(null);
const inlineMarkupEditor = ref<{
  kind: MarkupKind;
  points: Array<[number, number]>;
  params: number[];
  anchor: MarkupAnchor;
  style: MarkupStyle;
  docId: string | null;
  revId: string | undefined;
  layoutId: string | undefined;
  layoutName: string;
  persistEmptyOnCancel: boolean;
  worldPos: [number, number];
  value: string;
  placeholder: string;
  reviewRegion?: PendingReviewRegionState;
} | null>(null);
const photoPinComposer = ref<{
  point: [number, number];
  anchor: MarkupAnchor;
  style: MarkupStyle;
  docId: string | null;
  revId: string | undefined;
  layoutId: string | undefined;
  layoutName: string;
  caption: string;
  uploading: boolean;
  files: Array<{ file: File; previewUrl: string; name: string }>;
} | null>(null);
const photoPinLightbox = ref<{
  item: AnnotationItem;
  index: number;
  urls: Array<{ src: string | null; caption: string }>;
} | null>(null);
const markupSyncInFlight = ref<boolean>(false);
let componentUnmounted = false;
let markupFreehandPointerId: number | null = null;
let markupCloudDragPointerId: number | null = null;
let markupCloudDragStartScreen: { x: number; y: number } | null = null;
let markupCloudDragActive = false;
let markupCloudDragLeftStart = false;
let markupCloudDragChordLen = 1;
let markupReviewShapeDragPointerId: number | null = null;
let markupReviewShapeDragStartScreen: { x: number; y: number } | null = null;
let markupReviewShapeDragActive = false;
const TWO_POINT_DRAG_KINDS = new Set<MarkupKind>([
  'line',
  'rect',
  'ellipse',
  'arrow',
  'circle',
  'rev-cloud-rect',
]);
let markupShapeDragPointerId: number | null = null;
let markupShapeDragStartScreen: { x: number; y: number } | null = null;
let markupShapeDragActive = false;
const locallyDeletedAnnotationIds = new Set<string>();
let markupGripPointerId: number | null = null;
let localMarkupSeq = 1;
let localBookmarkSeq = 1;
let markupSyncSeq = 0;
let inFlightSyncWsBuffer: CollabAnnotationEvent[] | null = null;
let annotationFocusSeq = 0;
let bookmarkJumpSeq = 0;
let deferredSyncAfterDrag = false;
const stashedRemoteDuringDrag = new Map<string, AnnotationItem>();
const annotationMutationChains = new Map<string, Promise<void>>();
const annotationChainRootById = new Map<string, string>();
const annotationChainLayoutKey = new Map<string, string>();
const annotationChainDocId = new Map<string, string>();
const annotationChainEpoch = new Map<string, number>();
const annotationFaultedChains = new Set<string>();
const annotationServerIdByLocal = new Map<string, string>();
const annotationLastLocalAckedRev = new Map<string, number>();
const annotationPendingCount = new Map<string, number>();
const clearEpochByLayout = new Map<string, number>();
const clearBarrierByLayout = new Map<string, Promise<void>>();
const pendingLocalClearEchoCountByLayout = new Map<string, number>();
const submittingReplyIds = ref<string[]>([]);
const markupQuickFilter = ref<'all' | 'open' | 'resolved'>('all');
const DEFAULT_MARKUP_LIST_FILTERS: MarkupListFilterState = {
  status: 'all',
  severity: 'all',
  drift: 'all',
  assignee: '',
};
const markupListFilters = ref<MarkupListFilterState>({ ...DEFAULT_MARKUP_LIST_FILTERS });

function resetMarkupFilters(): void {
  markupQuickFilter.value = 'all';
  markupListFilters.value = { ...DEFAULT_MARKUP_LIST_FILTERS };
}

const markupReplyDrafts = ref<Record<string, string>>({});
const markupReplyDraftDocById = new Map<string, string>();

function clearSubmittedReplyDraft(ids: readonly string[], submittedBody: string): void {
  const trimmed = submittedBody.trim();
  if (!trimmed) return;
  for (const id of ids) {
    if (!id) continue;
    if ((markupReplyDrafts.value[id] ?? '').trim() === trimmed) {
      handleUpdateMarkupReplyDraft({ annotationId: id, value: '' });
    }
  }
}

function handleUpdateMarkupReplyDraft(payload: { annotationId: string; value: string }): void {
  if (!payload.value) {
    markupReplyDraftDocById.delete(payload.annotationId);
    if (!(payload.annotationId in markupReplyDrafts.value)) return;
    const next = { ...markupReplyDrafts.value };
    delete next[payload.annotationId];
    markupReplyDrafts.value = next;
  } else {
    if (activeDocId.value) {
      markupReplyDraftDocById.set(payload.annotationId, activeDocId.value);
    }
    markupReplyDrafts.value = {
      ...markupReplyDrafts.value,
      [payload.annotationId]: payload.value,
    };
  }
}

function addSubmittingReplyId(id: string): void {
  if (!submittingReplyIds.value.includes(id)) {
    submittingReplyIds.value = [...submittingReplyIds.value, id];
  }
}

function removeSubmittingReplyId(id: string): void {
  if (submittingReplyIds.value.includes(id)) {
    submittingReplyIds.value = submittingReplyIds.value.filter((x) => x !== id);
  }
}

function mergeAnnotationReplies(
  a?: readonly NonNullable<AnnotationItem['replies']>[number][],
  b?: readonly NonNullable<AnnotationItem['replies']>[number][],
): NonNullable<AnnotationItem['replies']> {
  const byId = new Map<string, NonNullable<AnnotationItem['replies']>[number]>();
  for (const r of a ?? []) byId.set(r.replyId, r);
  for (const r of b ?? []) byId.set(r.replyId, r);
  return Array.from(byId.values()).sort((x, y) => x.createdAtMs - y.createdAtMs);
}
const bookmarkMutationChains = new Map<string, Promise<void>>();
const bookmarkChainRootById = new Map<string, string>();
const bookmarkChainDocId = new Map<string, string>();
const bookmarkServerIdByLocal = new Map<string, string>();
const measureVersion = ref<number>(0);
const cameraVersion = ref<number>(0);
const measureActive = ref<boolean>(false);
const measureSubPanelOpen = ref<boolean>(false);
const measureScaleDrawerOpen = ref<boolean>(false);
const measureLedgerPreferredOpen = ref<boolean>(false);
const measureMode = ref<MeasureToolKind>('length');
const measureAngleMode = ref<'two-line' | 'three-point'>('three-point');
const measureCalibrationOpen = ref<boolean>(false);
const selectedMeasureId = ref<string | null>(null);
const measureSelectionCapsuleActive = ref<boolean>(false);
const lastArcMeasureId = ref<string | null>(null);
const measureNotice = ref<string | null>(null);
const draftPointsWorld = ref<WorldCoords[]>([]);
const draftFirstLineWorld = ref<[WorldCoords, WorldCoords] | null>(null);
const draftFirstLinePickWorld = ref<WorldCoords | null>(null);
const draftSpace = ref<MeasureSpaceDescriptor | null>(null);
const lockedViewportId = ref<number | null>(null);
const hoverMeasureSpace = ref<MeasureSpaceDescriptor | null>(null);
const twoPointCalActive = ref<boolean>(false);
const twoPointCalSource = ref<'subpanel' | 'dialog'>('subpanel');
const twoPointCalPointsWorld = ref<WorldCoords[]>([]);
const twoPointCalSpace = ref<MeasureSpaceDescriptor | null>(null);
const twoPointPending = ref<{
  referenceId: number;
  sessionKey: string;
  space: MeasureSpaceDescriptor;
  rawLength: number;
} | null>(null);
let nextTwoPointReferenceId = 1;
const twoPointPopoverAnchorWorld = ref<WorldCoords | null>(null);
const calibrationTargetSpace = ref<MeasureSpaceDescriptor | null>(null);
let canvasPointerDownPos: { x: number; y: number; button: number } | null = null;
let suppressNextCanvasClick = false;
let measureNoticeTimer: ReturnType<typeof setTimeout> | null = null;

// Drawing Compare & Multi-Sheet Overlay state (M3d: B-16)
const compareActiveTab = ref<'diff' | 'overlay'>('diff');
const compareMode = ref<CompareOverlayMode>('none');
const diffBaseSceneKey = ref<string>('');
const diffTargetSceneKey = ref<string>('');
const diffAlignment = ref<SheetAlignmentTransform>(createIdentityAlignment());
const diffRequiresManualRegistration = ref<boolean>(false);
const diffVisibility = ref<DiffVisibilityToggles>({
  added: true,
  removed: true,
  unchanged: true,
});
const diffCurtainEnabled = ref<boolean>(false);
const diffCurtainX = ref<number>(0.5);
const diffHotspots = ref<DiffHotspot[]>([]);
const activeHotspotIndex = ref<number>(-1);
const compareTilesSyncing = ref<boolean>(false);
const compareVramWarning = ref<string | null>(null);
const overlaySheets = ref<OverlaySheetUiEntry[]>([]);
const registrationWizard = ref<RegistrationWizardState | null>(null);
const registrationError = ref<string | null>(null);
let manualDiffPairKey: string | null = null;

const isCanvasPanning = ref<boolean>(false);

const isCanvasCrosshairMode = computed<boolean>(
  () =>
    activeTool.value === 'zoom-window' ||
    printCropActive.value ||
    measureActive.value ||
    markupActive.value ||
    twoPointCalActive.value ||
    Boolean(registrationWizard.value?.active),
);

function isSameMeasureSpace(
  a: MeasureSpaceDescriptor | null,
  b: MeasureSpaceDescriptor | null,
): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return (
    a.kind === b.kind &&
    a.spaceCode === b.spaceCode &&
    a.viewportId === b.viewportId &&
    a.viewportScale === b.viewportScale &&
    a.linearScale === b.linearScale &&
    a.isTilted3dProjection === b.isTilted3dProjection
  );
}

function syncHoverMeasureSpaceAtPointer(): void {
  if (
    !isPointerInCanvas ||
    !viewer ||
    viewer.isDisposed() ||
    !activeSceneKey.value ||
    !pointerWorld.value
  ) {
    return;
  }
  if (!isActivePaperLayout.value && !measureActive.value) {
    if (!isSameMeasureSpace(hoverMeasureSpace.value, DEFAULT_MODEL_SPACE)) {
      hoverMeasureSpace.value = DEFAULT_MODEL_SPACE;
    }
    return;
  }
  const coords = pointerWorld.value;
  try {
    const effPt: WorldCoords =
      snapEnabled.value && activeSnapResult.value
        ? { x: activeSnapResult.value.x, y: activeSnapResult.value.y }
        : coords;
    const snapVp =
      snapEnabled.value && activeSnapResult.value ? activeSnapResult.value.viewportId : null;
    const next = resolveUnlockedSpaceAtWorld(coords, effPt, snapVp);
    if (!isSameMeasureSpace(hoverMeasureSpace.value, next)) {
      hoverMeasureSpace.value = next;
    }
  } catch {
    if (hoverMeasureSpace.value !== null) {
      hoverMeasureSpace.value = null;
    }
  }
}

function applyPointerTelemetrySync(coords: WorldCoords): void {
  isPointerInCanvas = true;
  pointerWorld.value = coords;
  if (activeDocId.value) {
    collabClient?.sendCursorMove(
      coords.x,
      coords.y,
      hoverMeasureSpace.value?.viewportId ?? 0,
    );
  }
  if (viewer && !viewer.isDisposed()) {
    const reg = registrationWizard.value;
    if (snapEnabled.value && isSnapPickingContextActive.value) {
      if (reg?.active && (reg.step === 'B1' || reg.step === 'B2')) {
        const cross = viewer.queryCrossSheetSnapAtWorld(
          coords.x,
          coords.y,
          reg.targetSceneKey,
          getActiveRegistrationTargetAlignment(),
        );
        activeSnapResult.value = cross
          ? {
              ...cross.targetHit,
              x: cross.alignedWorldA[0],
              y: cross.alignedWorldA[1],
            }
          : null;
        redrawSnapOverlay();
      } else if (reg?.active && (reg.step === 'A1' || reg.step === 'A2')) {
        const baseKey = getActiveRegistrationBaseSceneKey();
        viewer.querySnapAtWorld(
          coords.x,
          coords.y,
          baseKey
            ? {
                sceneKey: baseKey,
                radiusWorld:
                  snapAperturePx.value / Math.max(1e-9, viewer.getCamera().scale),
              }
            : undefined,
        );
      } else {
        viewer.querySnapAtWorld(
          coords.x,
          coords.y,
          snapBasePoint.value || lockedViewportId.value !== null
            ? {
                ...(snapBasePoint.value ? { basePointWorld: snapBasePoint.value } : {}),
                ...(lockedViewportId.value !== null
                  ? { lockedViewportId: lockedViewportId.value }
                  : {}),
              }
            : undefined,
        );
      }
    } else if (activeSnapResult.value !== null) {
      activeSnapResult.value = null;
      redrawSnapOverlay();
    }
    syncHoverMeasureSpaceAtPointer();
  }
}

const pointerTelemetryCoalescer = createLeadingTrailingRafCoalescer<WorldCoords>(
  applyPointerTelemetrySync,
  () => !componentUnmounted && isPointerInCanvas,
);

function flushPendingPointerTelemetrySync(): void {
  pointerTelemetryCoalescer.flush();
}

function cancelPointerTelemetryRaf(): void {
  pointerTelemetryCoalescer.cancel();
}

const availableCompareSheets = computed<CompareSheetOption[]>(() => {
  void revisionsCacheVersion.value;
  const opts: CompareSheetOption[] = [];
  const seenKeys = new Set<string>();
  for (const doc of drawings.value) {
    const revMap = revisionsByDocId.get(doc.docId);
    const hasMultipleRevs = (revMap?.size ?? 0) > 1;
    for (const lay of doc.layouts) {
      const sceneKey = makeSceneKey(doc.docId, lay.layoutId);
      if (seenKeys.has(sceneKey)) continue;
      seenKeys.add(sceneKey);
      opts.push({
        sceneKey,
        docId: doc.docId,
        layoutId: lay.layoutId,
        label:
          hasMultipleRevs && doc.revNo != null
            ? `${doc.title} (V${doc.revNo}) · ${lay.name}`
            : `${doc.title} · ${lay.name}`,
        isPaper: lay.isPaper,
      });
    }
    if (revMap) {
      const sortedHist = Array.from(revMap.values()).sort(
        (a, b) => (b.revNo ?? 0) - (a.revNo ?? 0),
      );
      for (const histDoc of sortedHist) {
        if (histDoc.revId && histDoc.revId === doc.revId) continue;
        for (const lay of histDoc.layouts) {
          const sceneKey = makeSceneKey(histDoc.docId, lay.layoutId);
          if (seenKeys.has(sceneKey)) continue;
          seenKeys.add(sceneKey);
          opts.push({
            sceneKey,
            docId: histDoc.docId,
            layoutId: lay.layoutId,
            label: `${histDoc.title} (V${histDoc.revNo ?? 1}) · ${lay.name}`,
            isPaper: lay.isPaper,
          });
        }
      }
    }
  }
  return opts;
});

const displayedPointerWorld = computed<WorldCoords | null>(() =>
  activeSnapResult.value
    ? { x: activeSnapResult.value.x, y: activeSnapResult.value.y }
    : pointerWorld.value,
);

const activeSnapLabel = computed<string | null>(() =>
  activeSnapResult.value ? SNAP_KIND_LABELS[activeSnapResult.value.kind] : null,
);

// Color scheme state (persists explicit 'dark' | 'light' | 'gray' in localStorage)
const themePreference = ref<ThemePreference>(readSavedThemePreference());
const resolvedTheme = computed<BackgroundTheme>(() => themePreference.value);

const activeDrawing = computed<DrawingDetailDto | null>(
  () => drawings.value.find((d) => d.docId === activeDocId.value) ?? null,
);
const hasActiveDrawing = computed<boolean>(() => Boolean(activeDrawing.value));

const workbenchCanvasCursorClass = computed<string>(() => {
  if (activeView.value !== 'workbench' || !hasActiveDrawing.value) {
    return 'cursor-default';
  }
  if (isCanvasPanning.value) {
    return 'cursor-grabbing';
  }
  if (isCanvasCrosshairMode.value) {
    return 'cursor-crosshair';
  }
  return 'cursor-grab';
});

// Unified Global Default-ON OSnap: active across Pan, Measure, and Markup whenever enabled & drawing loaded;
// pauses only during active pan drag, print crop, or zoom-window selection.
const isSnapPickingContextActive = computed<boolean>(
  () =>
    activeView.value === 'workbench' &&
    hasActiveDrawing.value &&
    snapEnabled.value &&
    !isCanvasPanning.value &&
    !printCropActive.value &&
    activeTool.value !== 'zoom-window',
);

watch(isSnapPickingContextActive, (active) => {
  if (!active) {
    if (activeSnapResult.value !== null) {
      activeSnapResult.value = null;
      redrawSnapOverlay();
    }
    syncHoverMeasureSpaceAtPointer();
  } else {
    if (isPointerInCanvas && lastPointerScreen && viewer && !viewer.isDisposed()) {
      pointerWorld.value = viewer
        .getCamera()
        .screenToWorld(lastPointerScreen.x, lastPointerScreen.y);
    }
    refreshActiveSnap();
    syncHoverMeasureSpaceAtPointer();
  }
});

const displaySettingsMode = computed<'full' | 'theme-only'>(() =>
  activeView.value === 'workbench' && hasActiveDrawing.value ? 'full' : 'theme-only',
);

const activeLayout = computed<LayoutDto | null>(
  () => activeDrawing.value?.layouts.find((l) => l.layoutId === activeLayoutId.value) ?? null,
);

const activeSceneKey = computed<string | null>(() =>
  activeDocId.value && activeLayoutId.value
    ? makeSceneKey(activeDocId.value, activeLayoutId.value)
    : null,
);

const activeThumbnailUrl = computed<string | null>(() =>
  activeSceneKey.value ? (thumbnailsBySceneKey.value[activeSceneKey.value] ?? null) : null,
);

const activeMissingImages = computed<readonly string[]>(
  () => activeDrawing.value?.missingImages ?? [],
);

const activeSearchMatch = computed<TextSearchMatch | null>(() => {
  if (!searchPanelOpen.value) return null;
  const idx = activeSearchIndex.value;
  if (idx < 0 || idx >= searchResults.value.length) return null;
  return searchResults.value[idx] ?? null;
});

const visibleLayerCount = computed(() => layers.value.filter((l) => l.runtimeVisible).length);
const layerNamesById = computed<Record<number, string>>(() => {
  const map: Record<number, string> = {};
  for (const layer of layers.value) {
    map[layer.layerId] = layer.name;
  }
  return map;
});
const totalPrimitiveCount = computed(() => {
  const counts = sceneSummary.value?.counts;
  if (!counts) return activeLayout.value?.primCount ?? 0;
  const baseCount = counts.lines + counts.tris + counts.texts;
  const tilePrims =
    sceneSummary.value?.tiles?.reduce((acc, t) => acc + Math.max(0, t.primCount), 0) ?? 0;
  return Math.max(activeLayout.value?.primCount ?? 0, baseCount + tilePrims);
});

const activeMeasureUnitMeta = computed<MeasureSceneUnitMeta>(() => ({
  insUnits: sceneSummary.value?.head.insUnits ?? 4,
  measurement: sceneSummary.value?.head.measurement ?? 1,
}));

const isActivePaperLayout = computed<boolean>(
  () => Boolean(activeLayout.value?.isPaper) || (sceneSummary.value?.head.layoutKind ?? 0) !== 0,
);

const activeLayoutUcsIconOff = computed<boolean>(() => {
  const layouts = sceneSummary.value?.layouts;
  if (!layouts || layouts.length === 0) return false;
  const activeName = activeLayout.value?.name;
  const matched =
    (activeName ? layouts.find((l) => l.name === activeName) : undefined) ?? layouts[0];
  if (!matched) return false;
  return Boolean(matched.ucsIconOff) || (matched.flags & LAYOUT_FLAG_UCSICON_OFF) !== 0;
});

const ucsIconVisible = computed<boolean>(
  () =>
    activeView.value === 'workbench' &&
    showUcsIcon.value &&
    !activeLayoutUcsIconOff.value &&
    Boolean(activeDrawing.value),
);

const defaultLayoutMeasureSpace = computed<MeasureSpaceDescriptor>(() =>
  isActivePaperLayout.value ? DEFAULT_PAPER_SPACE : DEFAULT_MODEL_SPACE,
);

const availableMeasureSpaces = computed<MeasureSpaceDescriptor[]>(() => {
  void sceneSummary.value;
  void activeSceneKey.value;
  if (viewer && !viewer.isDisposed() && activeSceneKey.value) {
    try {
      return viewer.getAvailableMeasureSpaces(activeSceneKey.value);
    } catch {
      // Fallback below
    }
  }
  return [defaultLayoutMeasureSpace.value];
});

const activeMeasureSpace = computed<MeasureSpaceDescriptor>(() => {
  void measureVersion.value;
  if (
    (measureCalibrationOpen.value || measureScaleDrawerOpen.value || twoPointCalActive.value) &&
    calibrationTargetSpace.value
  ) {
    return calibrationTargetSpace.value;
  }
  if (draftSpace.value) return draftSpace.value;
  if (activeSceneKey.value) {
    if (selectedMeasureId.value) {
      const selectedRec = measureStore.getItem(activeSceneKey.value, selectedMeasureId.value);
      if (selectedRec) return selectedRec.space;
    }
    if (hoverMeasureSpace.value) return hoverMeasureSpace.value;
    const sceneItems = measureStore.getItems(activeSceneKey.value);
    const lastSceneRec = sceneItems.length > 0 ? sceneItems[sceneItems.length - 1] : null;
    if (lastSceneRec) return lastSceneRec.space;
  } else if (hoverMeasureSpace.value) {
    return hoverMeasureSpace.value;
  }
  if (calibrationTargetSpace.value) return calibrationTargetSpace.value;
  return defaultLayoutMeasureSpace.value;
});

const activeMeasureSpaceKey = computed(() => makeMeasureSpaceKey(activeMeasureSpace.value));

const activeCalibrationState = computed(() => {
  void measureVersion.value;
  if (!activeSceneKey.value) return { factor: 1, presetLabel: '1:1' as string | null };
  return measureStore.getCalibration(activeSceneKey.value, activeMeasureSpaceKey.value);
});

const activeCalibrationFactor = computed<number>(() => activeCalibrationState.value.factor);

const activeTwoPointRawLength = computed<number | null>(() => {
  const pending = twoPointPending.value;
  if (!pending || pending.sessionKey !== activeSceneKey.value) return null;
  if (makeMeasureSpaceKey(pending.space) !== activeMeasureSpaceKey.value) return null;
  return pending.rawLength;
});

const measureDisplayUnit = computed<MeasureDisplayUnit>(() => {
  void measureVersion.value;
  return measureStore.getFormatSettings().displayUnit;
});

const measurePrecision = computed<number>(() => {
  void measureVersion.value;
  return measureStore.getFormatSettings().precision;
});

const measureSourceUnitOverride = computed<number | null>(() => {
  void measureVersion.value;
  if (!activeDocId.value) return null;
  return measureStore.getSourceUnitOverrideForDoc(activeDocId.value);
});

const activeMeasureItems = computed<EvaluatedMeasurement[]>(() => {
  void measureVersion.value;
  if (!wasmReady.value || !activeSceneKey.value) return [];
  return measureStore.evaluateSession(activeSceneKey.value, activeMeasureUnitMeta.value);
});

const hasMeasureDraft = computed<boolean>(
  () =>
    draftPointsWorld.value.length > 0 ||
    draftFirstLineWorld.value !== null ||
    twoPointCalPointsWorld.value.length > 0,
);

const twoPointScalePopoverProp = computed<TwoPointScalePopoverState | null>(() => {
  void cameraVersion.value;
  void measureVersion.value;
  const pending = twoPointPending.value;
  const anchorWorld = twoPointPopoverAnchorWorld.value;
  if (
    !pending ||
    !anchorWorld ||
    pending.sessionKey !== activeSceneKey.value ||
    !viewer ||
    viewer.isDisposed()
  ) {
    return null;
  }
  const cam = viewer.getCamera();
  const unit = measureDisplayUnit.value;
  const precision = measurePrecision.value;
  const cal = measureStore.getCalibration(pending.sessionKey, makeMeasureSpaceKey(pending.space));
  const srcMm = resolveSpaceSourceMm(
    pending.space,
    activeMeasureUnitMeta.value,
    measureSourceUnitOverride.value,
  );
  const currentScaled = (pending.rawLength * cal.factor * srcMm) / DISPLAY_UNIT_MM[unit];
  return {
    referenceId: pending.referenceId,
    anchorRte: [anchorWorld.x - cam.originX, anchorWorld.y - cam.originY],
    rawLength: pending.rawLength,
    currentDisplayLengthText: `${currentScaled.toFixed(precision)} ${unit}`,
    defaultUnit: unit,
    spaceBadge: formatMeasureSpaceBadge(pending.space),
  };
});

const measureArcLiveDraft = computed<{
  radius: number;
  totalAngleDeg: number;
  arcLength: number;
  chordLength: number;
  arcDraft: MeasureArcDraftGeometry | null;
} | null>(() => {
  void cameraVersion.value;
  void measureVersion.value;
  if (
    !measureActive.value ||
    measureMode.value !== 'arc' ||
    twoPointCalActive.value ||
    !wasmReady.value ||
    !activeSceneKey.value ||
    !viewer ||
    viewer.isDisposed()
  ) {
    return null;
  }
  const cursorWorld = displayedPointerWorld.value;
  if (!cursorWorld || draftPointsWorld.value.length === 0) return null;

  const cam = viewer.getCamera();
  const ox = cam.originX;
  const oy = cam.originY;
  const sp = draftSpace.value ?? activeMeasureSpace.value;
  const unit = measureDisplayUnit.value;
  const precision = measurePrecision.value;
  const cal = measureStore.getCalibration(activeSceneKey.value, makeMeasureSpaceKey(sp));
  const meta = activeMeasureUnitMeta.value;
  const override = measureSourceUnitOverride.value;

  if (draftPointsWorld.value.length === 1) {
    const p0 = draftPointsWorld.value[0]!;
    try {
      const seg = viewer.measureLengthBetweenWorld(p0, cursorWorld, sp);
      const srcMm = resolveSpaceSourceMm(sp, meta, override);
      const chordLength = (seg.rawLength * cal.factor * srcMm) / DISPLAY_UNIT_MM[unit];
      return {
        radius: 0,
        totalAngleDeg: 0,
        arcLength: 0,
        chordLength,
        arcDraft: null,
      };
    } catch {
      return null;
    }
  }

  if (draftPointsWorld.value.length >= 2) {
    const pStart = draftPointsWorld.value[0]!;
    const pEnd = draftPointsWorld.value[1]!;
    const rStart: [number, number] = [pStart.x - ox, pStart.y - oy];
    const rEnd: [number, number] = [pEnd.x - ox, pEnd.y - oy];
    const rOn: [number, number] = [cursorWorld.x - ox, cursorWorld.y - oy];
    try {
      const evaluated = evaluateThreePointArcDraft(rStart, rEnd, rOn, sp, {
        displayUnit: unit,
        precision,
        calibrationFactor: cal.factor,
        meta,
        sourceUnitOverride: override,
      });
      const rRte = Math.hypot(rStart[0] - evaluated.centerRte[0], rStart[1] - evaluated.centerRte[1]);
      const midPointRte: [number, number] = evaluated.isCollinear
        ? [(rStart[0] + rEnd[0]) * 0.5, (rStart[1] + rEnd[1]) * 0.5]
        : [
            evaluated.centerRte[0] +
              Math.cos(evaluated.startAngleRad + evaluated.sweepAngleRad * 0.5) * rRte,
            evaluated.centerRte[1] +
              Math.sin(evaluated.startAngleRad + evaluated.sweepAngleRad * 0.5) * rRte,
          ];
      return {
        radius: evaluated.radius,
        totalAngleDeg: evaluated.totalAngleDeg,
        arcLength: evaluated.arcLength,
        chordLength: evaluated.chordLength,
        arcDraft: {
          isCollinear: evaluated.isCollinear,
          centerRte: evaluated.centerRte,
          radiusRte: rRte,
          startAngleRad: evaluated.startAngleRad,
          sweepAngleRad: evaluated.sweepAngleRad,
          midPointRte,
          arcLengthText: `弧长 ${evaluated.arcLength.toFixed(precision)} ${unit}`,
          secondaryText: evaluated.isCollinear
            ? `弦 ${evaluated.chordLength.toFixed(precision)} ${unit} · ${evaluated.totalAngleDeg.toFixed(precision)}°`
            : `R ${evaluated.radius.toFixed(precision)} · 弦 ${evaluated.chordLength.toFixed(precision)} ${unit} · ${evaluated.totalAngleDeg.toFixed(precision)}°`,
        },
      };
    } catch {
      return null;
    }
  }

  return null;
});

const measureDraftOverlay = computed<MeasureDraftOverlayState | null>(() => {
  void cameraVersion.value;
  void measureVersion.value;
  if (!measureActive.value && !twoPointCalActive.value) return null;
  if (!viewer || viewer.isDisposed()) return null;
  const cam = viewer.getCamera();
  const ox = cam.originX;
  const oy = cam.originY;
  const toRte = (p: WorldCoords): [number, number] => [p.x - ox, p.y - oy];
  const cursorWorld = displayedPointerWorld.value;
  const cursorRte: [number, number] | null = cursorWorld ? toRte(cursorWorld) : null;

  let livePreviewText: string | null = null;
  if (wasmReady.value && cursorWorld && activeSceneKey.value) {
    try {
      if (twoPointCalActive.value && twoPointCalPointsWorld.value.length === 1) {
        const p0 = twoPointCalPointsWorld.value[0]!;
        const sp = twoPointCalSpace.value ?? undefined;
        const preview = viewer.measureLengthBetweenWorld(p0, cursorWorld, sp);
        livePreviewText = `参考距 ${preview.rawLength.toFixed(measurePrecision.value)}`;
      } else if (!twoPointCalActive.value && measureMode.value === 'length' && draftPointsWorld.value.length === 1) {
        const p0 = draftPointsWorld.value[0]!;
        const recInput = viewer.measureLengthBetweenWorld(p0, cursorWorld, draftSpace.value ?? undefined);
        const tempRec: MeasurementRecord = {
          ...recInput,
          id: '__preview__',
          sessionKey: activeSceneKey.value,
          calloutOffsetPx: [0, 0],
          createdAtMs: 0,
        };
        const ev = measureStore.evaluateItem(tempRec, activeMeasureUnitMeta.value);
        livePreviewText = ev.primaryFormatted;
      } else if (!twoPointCalActive.value && measureMode.value === 'polyline' && draftPointsWorld.value.length >= 1) {
        const pts = [...draftPointsWorld.value, cursorWorld];
        const recInput = viewer.measurePolylineWorld(pts, draftSpace.value ?? undefined);
        const tempRec: MeasurementRecord = {
          ...recInput,
          id: '__preview__',
          sessionKey: activeSceneKey.value,
          calloutOffsetPx: [0, 0],
          createdAtMs: 0,
        };
        const ev = measureStore.evaluateItem(tempRec, activeMeasureUnitMeta.value);
        const segs = ev.values.segmentLengths ?? [];
        const lastSeg = segs.length > 0 ? segs[segs.length - 1]! : 0;
        livePreviewText = `本段 ${lastSeg.toFixed(ev.precision)} ${ev.unit} · 累计 ${ev.primaryFormatted}`;
      } else if (
        !twoPointCalActive.value &&
        measureMode.value === 'area' &&
        draftPointsWorld.value.length >= 2
      ) {
        const pts = [...draftPointsWorld.value, cursorWorld];
        const recInput = viewer.measurePolygonAreaWorld(pts, draftSpace.value ?? undefined);
        if (recInput) {
          const tempRec: MeasurementRecord = {
            ...recInput,
            id: '__preview__',
            sessionKey: activeSceneKey.value,
            calloutOffsetPx: [0, 0],
            createdAtMs: 0,
          };
          const ev = measureStore.evaluateItem(tempRec, activeMeasureUnitMeta.value);
          const perim = ev.values.perimeter ?? 0;
          livePreviewText = `面积 ${ev.primaryFormatted} · 周长 ${perim.toFixed(ev.precision)} ${ev.unit}`;
        }
      } else if (
        !twoPointCalActive.value &&
        measureMode.value === 'angle' &&
        measureAngleMode.value === 'three-point' &&
        draftPointsWorld.value.length === 2
      ) {
        const v = draftPointsWorld.value[0]!;
        const a = draftPointsWorld.value[1]!;
        const recInput = viewer.measureAngleFromPointsWorld(v, a, cursorWorld, draftSpace.value ?? undefined);
        livePreviewText = `${recInput.angleDeg.toFixed(measurePrecision.value)}°`;
      } else if (
        !twoPointCalActive.value &&
        measureMode.value === 'arc' &&
        measureArcLiveDraft.value
      ) {
        livePreviewText =
          draftPointsWorld.value.length === 1
            ? `弦长 ${measureArcLiveDraft.value.chordLength.toFixed(measurePrecision.value)} ${measureDisplayUnit.value}`
            : `${measureArcLiveDraft.value.arcLength.toFixed(measurePrecision.value)} ${measureDisplayUnit.value}`;
      }
    } catch {
      livePreviewText = null;
    }
  }

  return {
    tool: measureMode.value,
    areaMode: 'polygon',
    angleMode: measureAngleMode.value,
    pointsRte: draftPointsWorld.value.map(toRte),
    firstLineRte: draftFirstLineWorld.value
      ? [toRte(draftFirstLineWorld.value[0]), toRte(draftFirstLineWorld.value[1])]
      : null,
    cursorRte,
    livePreviewText,
    twoPointCalActive: twoPointCalActive.value,
    twoPointCalPointsRte: twoPointCalPointsWorld.value.map(toRte),
    arcDraft: measureArcLiveDraft.value?.arcDraft ?? null,
  };
});

const measureHintText = computed<string | null>(() => {
  if (twoPointCalActive.value) {
    return twoPointCalPointsWorld.value.length === 0
      ? '两点校准：请在画布拾取已知基准线段第 1 点（Esc 取消）'
      : '两点校准：请拾取已知基准线段第 2 点（Backspace 撤销，Esc 取消）';
  }
  if (!measureActive.value) return null;
  if (measureScaleDrawerOpen.value) {
    return '输入图纸比例（默认 1:1），或使用两点拾取校准';
  }
  switch (measureMode.value) {
    case 'length':
      return draftPointsWorld.value.length === 0
        ? '点击图纸两点，测量直线段净距'
        : '请拾取终点（Backspace 撤销，Esc 取消）';
    case 'polyline':
      return draftPointsWorld.value.length === 0
        ? '依次拾取顶点，Enter / 双击 / 右键结束'
        : `已拾取 ${draftPointsWorld.value.length} 点 · Enter/双击/右键完成 · Backspace 撤销`;
    case 'area':
      return draftPointsWorld.value.length === 0
        ? '依次拾取多边形顶点，双击或右键闭合计算面积'
        : draftPointsWorld.value.length < 3
          ? `已拾取 ${draftPointsWorld.value.length} 点，至少拾取 3 点`
          : `已拾取 ${draftPointsWorld.value.length} 点 · Enter / 双击 / 右键闭合`;
    case 'angle':
      return measureAngleMode.value === 'two-line'
        ? draftFirstLineWorld.value
          ? '请拾取第 2 条直线段'
          : '依次选择两条相交直线，测量夹角'
        : draftPointsWorld.value.length === 0
          ? '依次拾取角顶点与两条边方向点，测量夹角'
          : draftPointsWorld.value.length === 1
            ? '请拾取第 1 条边方向点'
            : '请拾取第 2 条边方向点';
    case 'coordinate':
      return '捕捉任意端点或交点，读取世界坐标系 (X, Y)';
    case 'arc':
      return draftPointsWorld.value.length === 0
        ? '单击圆弧图元，或依次拾取起点、端点、弧上一点'
        : draftPointsWorld.value.length === 1
          ? '指定圆弧端点（确定弦段，Backspace 撤销）'
          : '指定圆弧上一点（实时预览劣弧/优弧，Backspace 撤销）';
  }
});

const statusCoordParts = computed<{ x: string; y: string; unit: string | null }>(() => {
  void measureVersion.value;
  const pt = displayedPointerWorld.value;
  if (!pt) return { x: '--', y: '--', unit: null };
  if (
    viewer &&
    !viewer.isDisposed() &&
    wasmReady.value &&
    activeSceneKey.value &&
    (measureActive.value || hoverMeasureSpace.value?.kind === 'viewport')
  ) {
    try {
      const statusSpace = draftSpace.value ?? hoverMeasureSpace.value;
      const coordRec = viewer.measureCoordinateAtWorld(
        pt.x,
        pt.y,
        statusSpace ?? undefined,
      );
      const ev = measureStore.evaluateItem(
        {
          ...coordRec,
          id: '__cursor__',
          sessionKey: activeSceneKey.value,
          calloutOffsetPx: [0, 0],
          createdAtMs: 0,
        },
        activeMeasureUnitMeta.value,
      );
      const x = ev.values.x ?? pt.x;
      const y = ev.values.y ?? pt.y;
      return {
        x: x.toFixed(ev.precision),
        y: y.toFixed(ev.precision),
        unit: ev.unit,
      };
    } catch {
      // Fallback to raw world coordinates below.
    }
  }
  return { x: pt.x.toFixed(2), y: pt.y.toFixed(2), unit: null };
});

const statusCoordText = computed<string>(() => {
  const { x, y, unit } = statusCoordParts.value;
  return unit ? `X ${x} · Y ${y} ${unit}` : `X ${x} · Y ${y}`;
});

const snapBasePointText = computed<string | null>(() => {
  void measureVersion.value;
  const bp = snapBasePoint.value;
  if (!bp) return null;
  if (viewer && !viewer.isDisposed() && wasmReady.value && activeSceneKey.value) {
    try {
      const baseSpace =
        snapBaseSpace.value ??
        draftSpace.value ??
        viewer.resolveMeasureSpaceAtWorld(bp.x, bp.y, lockedViewportId.value);
      const coordRec = viewer.measureCoordinateAtWorld(bp.x, bp.y, baseSpace ?? undefined);
      const ev = measureStore.evaluateItem(
        {
          ...coordRec,
          id: '__snap_base__',
          sessionKey: activeSceneKey.value,
          calloutOffsetPx: [0, 0],
          createdAtMs: 0,
        },
        activeMeasureUnitMeta.value,
      );
      const x = ev.values.x ?? bp.x;
      const y = ev.values.y ?? bp.y;
      return `(${x.toFixed(ev.precision)}, ${y.toFixed(ev.precision)})${ev.unit ? ` ${ev.unit}` : ''}`;
    } catch {
      // Fallback to raw world coordinates below.
    }
  }
  return `(${bp.x.toFixed(2)}, ${bp.y.toFixed(2)})`;
});

const statusSpaceBadge = computed<string | null>(() => {
  if (!activeDrawing.value) return null;
  if (!measureActive.value && hoverMeasureSpace.value?.kind !== 'viewport') return null;
  const sp = draftSpace.value ?? hoverMeasureSpace.value;
  return sp ? formatMeasureSpaceBadge(sp) : null;
});

function showMeasureNotice(msg: string): void {
  measureNotice.value = msg;
  if (measureNoticeTimer) clearTimeout(measureNoticeTimer);
  measureNoticeTimer = setTimeout(() => {
    measureNotice.value = null;
    measureNoticeTimer = null;
  }, 4200);
}

function clearMeasureNotice(): void {
  measureNotice.value = null;
  if (measureNoticeTimer) {
    clearTimeout(measureNoticeTimer);
    measureNoticeTimer = null;
  }
}

function clearMeasureDraft(): void {
  draftPointsWorld.value = [];
  draftFirstLineWorld.value = null;
  draftFirstLinePickWorld.value = null;
  draftSpace.value = null;
  lockedViewportId.value = null;
  if (measureActive.value) {
    setSnapBase(null);
    redrawSnapOverlay();
  }
}

function clearTwoPointCalState(): void {
  twoPointCalActive.value = false;
  twoPointCalPointsWorld.value = [];
  twoPointCalSpace.value = null;
  lockedViewportId.value = null;
  setSnapBase(null);
  redrawSnapOverlay();
}

function addCommittedMeasurement(input: MeasurementRecordInput): MeasurementRecord | null {
  if (!activeSceneKey.value) return null;
  const created = measureStore.addItem(activeSceneKey.value, input);
  selectedMeasureId.value = created.id;
  measureSelectionCapsuleActive.value = false;
  measureVersion.value += 1;
  return created;
}

function clearTwoPointPendingState(): void {
  twoPointPending.value = null;
  twoPointPopoverAnchorWorld.value = null;
}

function exitMeasureModeForCompare(): void {
  if (
    measureActive.value ||
    measureSubPanelOpen.value ||
    twoPointCalActive.value ||
    hasMeasureDraft.value ||
    measureLedgerOpen.value ||
    twoPointPopoverAnchorWorld.value !== null
  ) {
    clearMeasureDraft();
    clearTwoPointCalState();
    clearTwoPointPendingState();
    clearMeasureNotice();
    mobileDisplacedMeasureSubPanel.value = false;
    measureActive.value = false;
    measureSubPanelOpen.value = false;
    measureScaleDrawerOpen.value = false;
    measureLedgerOpen.value = false;
    measureSelectionCapsuleActive.value = false;
    lastArcMeasureId.value = null;
  }
  exitMarkupMode();
}

function blurExitedRailFocus(
  mode: 'measure' | 'markup' | 'zoom-window' | 'search' | 'bookmarks',
): void {
  if (typeof document === 'undefined') return;
  const active = document.activeElement;
  if (!(active instanceof HTMLElement)) return;
  const selector =
    mode === 'measure'
      ? '[data-testid="tool-measure"], [data-testid="measure-tool-subpanel"]'
      : mode === 'markup'
        ? '[data-testid="tool-markup"], [data-testid="markup-tool-subpanel"]'
        : mode === 'search'
          ? '[data-testid="tool-search"], [data-testid="text-search-panel"]'
          : mode === 'bookmarks'
            ? '[data-testid="tool-bookmarks"], [data-testid="bookmark-panel"]'
            : '[data-testid="tool-zoom-window"]';
  if (active.closest(selector)) {
    active.blur();
  }
}

function exitConflictingModesForLeftOverlay(): void {
  if (printCropActive.value) {
    cancelPrintCrop(false);
  }
  if (registrationWizard.value?.active) {
    cancelRegistrationWizard();
  }
  if (measureActive.value || measureLedgerOpen.value) {
    exitMeasureMode();
  }
  if (markupActive.value || markupListOpen.value) {
    exitMarkupMode();
  }
  if (activeTool.value !== 'pan') {
    activeTool.value = 'pan';
    windowZoomRect.value = null;
    if (viewer && !viewer.isDisposed()) {
      viewer.setTool('pan');
    }
    blurExitedRailFocus('zoom-window');
  } else {
    windowZoomRect.value = null;
    if (viewer && !viewer.isDisposed()) {
      viewer.setTool('pan');
    }
  }
}

function openSearchPanel(): void {
  if (bookmarkPanelOpen.value) {
    blurExitedRailFocus('bookmarks');
  }
  exitConflictingModesForLeftOverlay();
  activeView.value = 'workbench';
  searchPanelOpen.value = true;
  void ensureSearchIndexAndRun();
}

function closeSearchPanel(): void {
  const wasOpen = searchPanelOpen.value;
  searchPanelOpen.value = false;
  redrawSearchOverlay();
  activeTool.value = 'pan';
  windowZoomRect.value = null;
  if (viewer && !viewer.isDisposed()) {
    viewer.setTool('pan');
  }
  if (wasOpen) {
    blurExitedRailFocus('search');
  }
}

function openBookmarkPanel(): void {
  if (searchPanelOpen.value) {
    blurExitedRailFocus('search');
  }
  exitConflictingModesForLeftOverlay();
  activeView.value = 'workbench';
  bookmarkPanelOpen.value = true;
}

function closeBookmarkPanel(): void {
  const wasOpen = bookmarkPanelOpen.value;
  bookmarkPanelOpen.value = false;
  activeTool.value = 'pan';
  windowZoomRect.value = null;
  if (viewer && !viewer.isDisposed()) {
    viewer.setTool('pan');
  }
  if (wasOpen) {
    blurExitedRailFocus('bookmarks');
  }
}

function exitMeasureMode(): void {
  const wasMeasureActive = measureActive.value || measureSubPanelOpen.value;
  clearMeasureDraft();
  clearTwoPointCalState();
  clearTwoPointPendingState();
  clearMeasureNotice();
  clearMobileDisplacedIf('measure');
  mobileDisplacedMeasureSubPanel.value = false;
  measureActive.value = false;
  measureSubPanelOpen.value = false;
  measureScaleDrawerOpen.value = false;
  measureLedgerOpen.value = false;
  measureSelectionCapsuleActive.value = false;
  lastArcMeasureId.value = null;
  activeTool.value = 'pan';
  windowZoomRect.value = null;
  if (viewer && !viewer.isDisposed()) {
    viewer.setTool('pan');
  }
  if (wasMeasureActive) {
    blurExitedRailFocus('measure');
  }
}

function handleToggleMeasureMode(): void {
  if (measureActive.value) {
    activeView.value = 'workbench';
    if (
      activeLeftOverlay.value !== null ||
      (isNarrowMobile.value && (activeWorkbenchPanel.value !== null || identityPopoverOpen.value))
    ) {
      if (searchPanelOpen.value) {
        closeSearchPanel();
      }
      if (bookmarkPanelOpen.value) {
        closeBookmarkPanel();
      }
      if (isNarrowMobile.value) {
        activeWorkbenchPanel.value = null;
        identityPopoverOpen.value = false;
      }
      measureSubPanelOpen.value = true;
      return;
    }
    measureSubPanelOpen.value = !measureSubPanelOpen.value;
    return;
  }
  if (searchPanelOpen.value) {
    closeSearchPanel();
  }
  if (bookmarkPanelOpen.value) {
    closeBookmarkPanel();
  }
  exitMarkupMode();
  compareRequestSeq += 1;
  compareUploadIntentSeq += 1;
  pendingCompareFileOpen = false;
  if (compareMode.value !== 'none' || comparePanelOpen.value) {
    handleExitCompareOverlay();
  }
  if (registrationWizard.value?.active) {
    cancelRegistrationWizard();
  }
  if (activeTool.value === 'zoom-window') {
    activeTool.value = 'pan';
    windowZoomRect.value = null;
    viewer?.setTool('pan');
    blurExitedRailFocus('zoom-window');
  }
  activeView.value = 'workbench';
  selectedMarkupId.value = null;
  markupManager.select(null);
  markupVersion.value += 1;
  measureActive.value = true;
  measureSubPanelOpen.value = true;
  measureScaleDrawerOpen.value = false;
  activeWorkbenchPanel.value =
    measureLedgerPreferredOpen.value && !isNarrowMobile.value ? 'measure' : null;
}

function handleSetMeasureLedgerOpen(open: boolean): void {
  measureLedgerPreferredOpen.value = open;
  measureLedgerOpen.value = open;
}

function handleCloseMeasureLedger(): void {
  measureLedgerPreferredOpen.value = false;
  measureLedgerOpen.value = false;
}

function handleSetMeasureMode(mode: MeasureToolKind): void {
  clearMeasureDraft();
  clearTwoPointCalState();
  clearTwoPointPendingState();
  clearMeasureNotice();
  measureScaleDrawerOpen.value = false;
  measureSelectionCapsuleActive.value = false;
  lastArcMeasureId.value = null;
  measureMode.value = mode;
}

function handleSetMeasureScaleDrawerOpen(open: boolean): void {
  if (open) {
    // Pin explicit target space while drawer is open so hovering/selecting never retargets 1:N unexpectedly.
    calibrationTargetSpace.value = activeMeasureSpace.value;
    measureSelectionCapsuleActive.value = false;
  }
  measureScaleDrawerOpen.value = open;
}

function handleSetMeasureDisplayUnit(unit: MeasureDisplayUnit): void {
  measureStore.setDisplayUnit(unit);
  measureVersion.value += 1;
}

function handleToggleLayoutPanel(): void {
  layoutPanelOpen.value = !layoutPanelOpen.value;
}

function handleToggleLayerPanel(): void {
  layerPanelOpen.value = !layerPanelOpen.value;
}

const activeLayoutName = computed<string>(() => activeLayout.value?.name || 'Model');
const activeRevId = computed<string>(() => activeDrawing.value?.revId ?? '');
const canUploadDrawing = computed<boolean>(() => sessionCapabilities.value.has('drawing:upload'));
const canDeleteDrawing = computed<boolean>(() => sessionCapabilities.value.has('drawing:delete'));
const canExportDrawing = computed<boolean>(() => sessionCapabilities.value.has('drawing:export'));
const canManageBookmarks = computed<boolean>(() =>
  sessionCapabilities.value.has('bookmark:manage'),
);
const canCreateAnnotation = computed<boolean>(() =>
  sessionCapabilities.value.has('annotation:create'),
);
const canReplyAnnotation = computed<boolean>(() =>
  sessionCapabilities.value.has('annotation:reply'),
);
const canManageAnnotation = computed<boolean>(() =>
  sessionCapabilities.value.has('annotation:manage'),
);

const activeMarkupItems = computed<AnnotationItem[]>(() => {
  void markupVersion.value;
  return markupManager.list(activeLayoutName.value);
});

const activeBookmarks = computed<BookmarkItem[]>(() => {
  void bookmarkVersion.value;
  return bookmarkManager.list();
});

const hasMarkupDraft = computed<boolean>(
  () =>
    markupDraftPointsWcs.value.length > 0 ||
    markupCloudDragPointsWcs.value.length > 0 ||
    markupPendingReviewRegion.value !== null,
);

function canPerformMarkupHistoryMutation(
  peek: { opKind: 'create' | 'delete' | 'update'; authorSub: string } | null,
): boolean {
  if (!peek) return false;
  if (peek.opKind === 'create') {
    return canCreateAnnotation.value;
  }
  return (
    canManageAnnotation.value ||
    (canReplyAnnotation.value && peek.authorSub === reviewerSub.value)
  );
}

const markupCanUndo = computed<boolean>(() => {
  void markupVersion.value;
  return !markupSyncInFlight.value && canPerformMarkupHistoryMutation(markupManager.peekUndo());
});

const markupCanRedo = computed<boolean>(() => {
  void markupVersion.value;
  return !markupSyncInFlight.value && canPerformMarkupHistoryMutation(markupManager.peekRedo());
});

function currentMarkupWorldScale(): number {
  const cam = viewer && !viewer.isDisposed() ? viewer.getCamera() : null;
  if (!cam || !Number.isFinite(cam.scale) || cam.scale <= 0) return 1;
  return Math.max(1e-4, 12 / cam.scale);
}

function currentMarkupCameraScale(): number {
  const cam = viewer && !viewer.isDisposed() ? viewer.getCamera() : null;
  if (!cam || !Number.isFinite(cam.scale) || cam.scale <= 0) return 1;
  return Math.max(1e-9, cam.scale);
}

function currentMarkupWorldTextHeight(targetPx = 18): number {
  return computeDynamicWorldTextHeight(currentMarkupCameraScale(), targetPx);
}

function currentMarkupCloudChordLen(chordPx = 28): number {
  return computeDynamicCloudChordLen(currentMarkupCameraScale(), chordPx);
}

function buildCurrentMarkupStyle(): MarkupStyle {
  const presetDesc = STAMP_PRESETS.find((p) => p.id === stampPreset.value) ?? STAMP_PRESETS[0]!;
  const base: MarkupStyle = {
    color: markupColor.value,
    lineWidthPx: markupLineWidth.value,
    opacity: 1,
    fontSizePx: 14,
    bordered: markupTextBordered,
    worldTextHeight: currentMarkupWorldTextHeight(18),
    stampPreset: stampPreset.value,
    stampTitle: stampPreset.value === 'custom' ? stampCustomTitle.value : presetDesc.label,
    stampAuthor: stampCustomAuthor.value || reviewerName.value,
    stampDate: stampCustomDate.value,
  };
  if (markupKind.value === 'rev-cloud-leader') {
    base.regionShape = markupReviewShape.value;
    base.borderStyle = markupReviewBorderStyle.value;
    base.textColor = markupReviewTextColor.value;
  } else if (markupKind.value === 'leader-arrow') {
    base.borderStyle = 'all-border';
    base.textColor = 'contrast';
  } else if (markupKind.value === 'text') {
    base.bordered = false;
    base.borderStyle = 'no-border';
  }
  return base;
}

const markupReviewStage = computed<1 | 2 | 3>(() => {
  if (inlineMarkupEditor.value?.kind === 'rev-cloud-leader') return 3;
  if (markupKind.value === 'rev-cloud-leader' && markupPendingReviewRegion.value !== null) {
    return 2;
  }
  return 1;
});

const markupLeaderStage = computed<1 | 2 | 3>(() => {
  if (inlineMarkupEditor.value?.kind === 'leader-arrow') return 3;
  if (markupKind.value === 'leader-arrow' && markupDraftPointsWcs.value.length > 0) {
    return 2;
  }
  return 1;
});

const markupTransientHint = ref<string | null>(null);
let markupTransientHintTimer: ReturnType<typeof setTimeout> | null = null;

function clearMarkupTransientHint(): void {
  if (markupTransientHintTimer !== null) {
    clearTimeout(markupTransientHintTimer);
    markupTransientHintTimer = null;
  }
  markupTransientHint.value = null;
}

function flashMarkupTransientHint(message: string, durationMs = 2500): void {
  clearMarkupTransientHint();
  markupTransientHint.value = message;
  markupTransientHintTimer = setTimeout(() => {
    markupTransientHintTimer = null;
    markupTransientHint.value = null;
  }, durationMs);
}

const isReviewStage2 = computed<boolean>(
  () =>
    markupKind.value === 'rev-cloud-leader' &&
    (markupPendingReviewRegion.value !== null ||
      inlineMarkupEditor.value?.kind === 'rev-cloud-leader'),
);

const selectedMarkupItem = computed<AnnotationItem | null>(() => {
  void markupVersion.value;
  if (!selectedMarkupId.value) return null;
  return markupManager.get(selectedMarkupId.value) ?? null;
});

const markupSelectionCapsule = computed<{
  open: boolean;
  item: AnnotationItem | null;
  leftPx: number;
  topPx: number;
  canDelete: boolean;
}>(() => {
  void cameraVersion.value;
  void markupVersion.value;
  const item = selectedMarkupItem.value;
  if (
    activeView.value !== 'workbench' ||
    !hasActiveDrawing.value ||
    !markupsVisible.value ||
    !item ||
    markupActive.value ||
    hasMarkupDraft.value ||
    Boolean(inlineMarkupEditor.value) ||
    Boolean(photoPinComposer.value) ||
    Boolean(markupManager.getActiveGripDrag()) ||
    measureActive.value ||
    printCropActive.value ||
    activeTool.value === 'zoom-window' ||
    !viewer ||
    viewer.isDisposed() ||
    !canvasRef.value
  ) {
    return { open: false, item: null, leftPx: 0, topPx: 0, canDelete: false };
  }
  const tess = markupManager.tessellate(item);
  if (!tess) {
    return { open: false, item: null, leftPx: 0, topPx: 0, canDelete: false };
  }
  let [minX, minY, maxX, maxY] = tess.bboxWcs;
  if (item.kind === 'rev-cloud-leader' && isReviewLeaderV2Params(item.geometry.params)) {
    const p = item.geometry.params;
    minX = Math.min(minX, p[4]!, p[6]!);
    maxX = Math.max(maxX, p[4]!, p[6]!);
    minY = Math.min(minY, p[5]!, p[7]!);
    maxY = Math.max(maxY, p[5]!, p[7]!);
  } else if (item.kind === 'text' && item.geometry.params.length >= 4) {
    const p = item.geometry.params;
    minX = Math.min(minX, p[0]!, p[2]!);
    maxX = Math.max(maxX, p[0]!, p[2]!);
    minY = Math.min(minY, p[1]!, p[3]!);
    maxY = Math.max(maxY, p[1]!, p[3]!);
  }
  const cam = viewer.getCamera();
  const rect = canvasRef.value.getBoundingClientRect();
  const c00 = cam.worldToScreen(minX, minY);
  const c10 = cam.worldToScreen(maxX, minY);
  const c11 = cam.worldToScreen(maxX, maxY);
  const c01 = cam.worldToScreen(minX, maxY);
  const screenLeft = rect.left + Math.min(c00[0], c10[0], c11[0], c01[0]);
  const screenRight = rect.left + Math.max(c00[0], c10[0], c11[0], c01[0]);
  const screenTop = rect.top + Math.min(c00[1], c10[1], c11[1], c01[1]);
  const screenBottom = rect.top + Math.max(c00[1], c10[1], c11[1], c01[1]);
  const vw = typeof window !== 'undefined' ? window.innerWidth : Math.max(640, rect.width);
  const vh = typeof window !== 'undefined' ? window.innerHeight : Math.max(480, rect.height);
  const halfW = 104;
  const centerX = 0.5 * (screenLeft + screenRight);
  const leftPx = Math.max(halfW + 12, Math.min(vw - halfW - 12, centerX));
  let topbarOffsetPx = 60;
  if (typeof document !== 'undefined' && typeof getComputedStyle === 'function') {
    const rawOffset = getComputedStyle(document.documentElement).getPropertyValue('--xcad-topbar-offset');
    const parsedOffset = Number.parseFloat(rawOffset);
    if (Number.isFinite(parsedOffset) && parsedOffset > 0) {
      topbarOffsetPx = parsedOffset;
    }
  }
  const minTop = Math.round(topbarOffsetPx) + 8;
  const maxTop = Math.max(minTop, vh - 112);
  let topPx = screenTop - 42;
  if (topPx < minTop) {
    topPx = screenBottom + 10;
  }
  topPx = Math.max(minTop, Math.min(maxTop, topPx));
  return {
    open: true,
    item,
    leftPx,
    topPx,
    canDelete: canEditOrDeleteMarkup(item),
  };
});

const selectedMeasureItem = computed<EvaluatedMeasurement | null>(() => {
  if (!selectedMeasureId.value) return null;
  return activeMeasureItems.value.find((item) => item.record.id === selectedMeasureId.value) ?? null;
});

const measureSelectionCapsule = computed<{
  open: boolean;
  item: EvaluatedMeasurement | null;
  leftPx: number;
  topPx: number;
}>(() => {
  void cameraVersion.value;
  void measureVersion.value;
  const item = selectedMeasureItem.value;
  if (
    activeView.value !== 'workbench' ||
    !hasActiveDrawing.value ||
    !measureSelectionCapsuleActive.value ||
    selectedMarkupId.value !== null ||
    !item ||
    twoPointCalActive.value ||
    twoPointPopoverAnchorWorld.value !== null ||
    hasMeasureDraft.value ||
    markupActive.value ||
    hasMarkupDraft.value ||
    Boolean(inlineMarkupEditor.value) ||
    Boolean(photoPinComposer.value) ||
    comparePanelOpen.value ||
    printCropActive.value ||
    activeTool.value === 'zoom-window' ||
    Boolean(registrationWizard.value?.active) ||
    !viewer ||
    viewer.isDisposed() ||
    !canvasRef.value
  ) {
    return { open: false, item: null, leftPx: 0, topPx: 0 };
  }

  const cam = viewer.getCamera();
  const rect = canvasRef.value.getBoundingClientRect();
  const vw = typeof window !== 'undefined' ? window.innerWidth : Math.max(640, rect.width);
  const vh = typeof window !== 'undefined' ? window.innerHeight : Math.max(480, rect.height);
  let topbarOffsetPx = 60;
  let measuredCardHeightPx: number | null = null;
  if (typeof document !== 'undefined') {
    if (typeof getComputedStyle === 'function') {
      const rawOffset = getComputedStyle(document.documentElement).getPropertyValue('--xcad-topbar-offset');
      const parsedOffset = Number.parseFloat(rawOffset);
      if (Number.isFinite(parsedOffset) && parsedOffset > 0) {
        topbarOffsetPx = parsedOffset;
      }
    }
    const calloutEl = document.querySelector(`[data-testid="measure-callout-${item.record.id}"]`);
    if (calloutEl) {
      const cr = calloutEl.getBoundingClientRect();
      if (cr.height > 0) {
        measuredCardHeightPx = cr.height;
      }
    }
  }
  const pos = computeMeasureSelectionCapsulePosition({
    camera: cam,
    canvasRect: { left: rect.left, top: rect.top, width: rect.width, height: rect.height },
    item,
    viewportWidth: vw,
    viewportHeight: vh,
    topbarOffsetPx,
    measuredCardHeightPx,
  });
  return {
    open: true,
    item,
    leftPx: pos.leftPx,
    topPx: pos.topPx,
  };
});

const markupDraftOverlay = computed<MarkupDraftOverlay | null>(() => {
  if (!markupActive.value) return null;
  if (markupCloudDragPointsWcs.value.length >= 2) {
    const dragPts: Array<[number, number]> = [...markupCloudDragPointsWcs.value];
    if (markupCursorWorld.value) {
      const last = dragPts[dragPts.length - 1];
      if (!last || Math.hypot(markupCursorWorld.value[0] - last[0], markupCursorWorld.value[1] - last[1]) > 1e-6) {
        dragPts.push(markupCursorWorld.value);
      }
    }
    return {
      kind: markupKind.value,
      params: [],
      style: buildCurrentMarkupStyle(),
      contentText: '',
      solidPreview: true,
      openCloudDraft: {
        chordLen: markupCloudDragChordLen,
        points: dragPts,
      },
    };
  }
  if (markupKind.value === 'rev-cloud-leader' && markupPendingReviewRegion.value) {
    const pending = markupPendingReviewRegion.value;
    const style: MarkupStyle = {
      ...pending.style,
      color: pending.colorKey,
      lineWidthPx: markupLineWidth.value,
      regionShape: pending.shape,
      borderStyle: markupReviewBorderStyle.value,
      textColor: markupReviewTextColor.value,
      closed: pending.closed,
    };
    const ed = inlineMarkupEditor.value;
    if (ed) {
      return {
        kind: ed.kind,
        params: ed.params,
        style: ed.style,
        contentText: ed.value,
        solidPreview: true,
      };
    }
    const cursor = markupCursorWorld.value;
    if (cursor) {
      const tbWcs = computeMarkupTextBoxWcs(
        '审图意见',
        cursor,
        currentMarkupCameraScale(),
        style.worldTextHeight ?? currentMarkupWorldTextHeight(18),
      );
      const params = buildMarkupParams('rev-cloud-leader', pending.points, {
        worldUnitScale: pending.worldUnitScale,
        chordLen: pending.chordLen,
        closed: pending.closed,
        regionShape: pending.shape,
        borderStyle: markupReviewBorderStyle.value,
        textBoxWcs: tbWcs,
      });
      return {
        kind: 'rev-cloud-leader',
        params,
        style,
        contentText: '',
        solidPreview: true,
      };
    }
    // Render completed Stage-1 region solidly before pointer moves in Stage 2
    if (pending.shape === 'freehand-cloud') {
      const params = buildMarkupParams('rev-cloud-poly', pending.points, {
        worldUnitScale: pending.worldUnitScale,
        chordLen: pending.chordLen,
        closed: pending.closed,
      });
      return { kind: 'rev-cloud-poly', params, style, contentText: '', solidPreview: true };
    }
    const stage1Kind: MarkupKind =
      pending.shape === 'rect-cloud'
        ? 'rev-cloud-rect'
        : pending.shape === 'rect'
          ? 'rect'
          : pending.shape === 'ellipse'
            ? 'ellipse'
            : 'circle';
    const stage1Pts: Array<readonly [number, number]> =
      pending.shape === 'ellipse' && pending.points.length >= 2
        ? [
            [
              0.5 * (pending.points[0]![0] + pending.points[1]![0]),
              0.5 * (pending.points[0]![1] + pending.points[1]![1]),
            ],
            pending.points[1]!,
          ]
        : pending.points;
    const params = buildMarkupParams(stage1Kind, stage1Pts, {
      worldUnitScale: pending.worldUnitScale,
      chordLen: pending.chordLen,
    });
    return { kind: stage1Kind, params, style, contentText: '', solidPreview: true };
  }
  if (markupDraftPointsWcs.value.length === 0) {
    const ed = inlineMarkupEditor.value;
    if (!ed) return null;
    return {
      kind: ed.kind,
      params: ed.params,
      style: ed.style,
      contentText: ed.value,
      solidPreview: ed.kind === 'rev-cloud-leader',
    };
  }
  const pts: Array<[number, number]> = [...markupDraftPointsWcs.value];
  if (markupCursorWorld.value) {
    pts.push(markupCursorWorld.value);
  }
  if (pts.length < 2 && markupKind.value !== 'stamp' && markupKind.value !== 'text') {
    return null;
  }
  // Stage-1 live solid region preview for 5-shape review tool
  if (markupKind.value === 'rev-cloud-leader') {
    const shape = markupReviewShape.value;
    const style = buildCurrentMarkupStyle();
    if (shape === 'rect-cloud') {
      const params = buildMarkupParams('rev-cloud-rect', pts, {
        worldUnitScale: currentMarkupWorldScale(),
        chordLen: currentMarkupCloudChordLen(32),
      });
      return { kind: 'rev-cloud-rect', params, style, contentText: '', solidPreview: true };
    }
    if (shape === 'rect') {
      const params = buildMarkupParams('rect', pts, { worldUnitScale: currentMarkupWorldScale() });
      return { kind: 'rect', params, style, contentText: '', solidPreview: true };
    }
    if (shape === 'ellipse' && pts.length >= 2) {
      const cx = 0.5 * (pts[0]![0] + pts[1]![0]);
      const cy = 0.5 * (pts[0]![1] + pts[1]![1]);
      const params = buildMarkupParams('ellipse', [[cx, cy], pts[1]!], {
        worldUnitScale: currentMarkupWorldScale(),
      });
      return { kind: 'ellipse', params, style, contentText: '', solidPreview: true };
    }
    if (shape === 'circle') {
      const params = buildMarkupParams('circle', pts, { worldUnitScale: currentMarkupWorldScale() });
      return { kind: 'circle', params, style, contentText: '', solidPreview: true };
    }
  }
  const optChordLen =
    markupKind.value === 'rev-cloud-rect'
      ? currentMarkupCloudChordLen(32)
      : markupKind.value === 'rev-cloud-poly'
        ? currentMarkupCloudChordLen(28)
        : undefined;
  const params = buildMarkupParams(markupKind.value, pts, {
    worldUnitScale: currentMarkupWorldScale(),
    bordered: markupTextBordered,
    stampPreset: stampPreset.value,
    ...(optChordLen !== undefined ? { chordLen: optChordLen } : {}),
  });
  return {
    kind: markupKind.value,
    params,
    style: buildCurrentMarkupStyle(),
    contentText: '',
    solidPreview: markupKind.value === 'rev-cloud-poly' || markupKind.value === 'rev-cloud-rect',
  };
});

function clearMarkupDraft(): void {
  clearMarkupTransientHint();
  markupDraftPointsWcs.value = [];
  markupDraftAnchor.value = null;
  markupCursorWorld.value = null;
  markupFreehandPointerId = null;
  markupCloudDragPointsWcs.value = [];
  markupPendingReviewRegion.value = null;
  markupCloudDragPointerId = null;
  markupCloudDragStartScreen = null;
  markupCloudDragActive = false;
  markupCloudDragLeftStart = false;
  markupReviewShapeDragPointerId = null;
  markupReviewShapeDragStartScreen = null;
  markupReviewShapeDragActive = false;
  markupShapeDragPointerId = null;
  markupShapeDragStartScreen = null;
  markupShapeDragActive = false;
}

const inlineMarkupOverlayProp = computed<InlineMarkupTextEditorState | null>(() => {
  void cameraVersion.value;
  const ed = inlineMarkupEditor.value;
  if (!ed) return null;
  const borderStyle: MarkupTextBorderStyle =
    ed.style.borderStyle ?? (ed.kind === 'text' ? 'no-border' : 'all-border');
  const strokeToken = MARKUP_COLOR_TOKENS[ed.style.color] ?? '--color-markup-red';
  const textColorKey = ed.style.textColor ?? (ed.kind === 'text' ? ed.style.color : 'contrast');
  const textToken = MARKUP_COLOR_TOKENS[textColorKey] ?? '--color-markup-contrast';
  const worldTextH = ed.style.worldTextHeight;
  const fontPx =
    typeof worldTextH === 'number' && Number.isFinite(worldTextH) && worldTextH > 0
      ? Math.max(12, Math.min(28, Math.round(worldTextH * currentMarkupCameraScale())))
      : Math.max(12, Math.min(28, Math.round(ed.style.fontSizePx || 14)));
  let anchorAlign: 'center' | 'left' | 'right' | 'top-left' = 'top-left';
  if (ed.kind === 'rev-cloud-leader') {
    anchorAlign = 'center';
  } else if ((ed.kind === 'leader-arrow' || ed.kind === 'leader-ortho') && ed.params.length >= 4) {
    const n = ed.params.length;
    const lastX = ed.params[n - 2]!;
    const prevX = ed.params[n - 4]!;
    anchorAlign = lastX >= prevX ? 'left' : 'right';
  }
  return {
    kind: ed.kind,
    worldPos: ed.worldPos,
    value: ed.value,
    placeholder: ed.placeholder,
    borderStyle,
    strokeCssColor: `var(${strokeToken})`,
    textCssColor: `var(${textToken})`,
    fontPx,
    anchorAlign,
  };
});

function syncInlineReviewEditorGeometry(): void {
  const ed = inlineMarkupEditor.value;
  if (!ed || ed.kind !== 'rev-cloud-leader' || !ed.reviewRegion) return;
  const nextStyle: MarkupStyle = {
    ...ed.style,
    lineWidthPx: markupLineWidth.value,
    borderStyle: markupReviewBorderStyle.value,
    textColor: markupReviewTextColor.value,
  };
  const worldTextH = nextStyle.worldTextHeight ?? currentMarkupWorldTextHeight(18);
  const tbWcs = computeMarkupTextBoxWcs(
    ed.value.trim().length > 0 ? ed.value : ed.placeholder,
    ed.worldPos,
    currentMarkupCameraScale(),
    worldTextH,
  );
  const nextParams = buildMarkupParams('rev-cloud-leader', ed.reviewRegion.points, {
    worldUnitScale: ed.reviewRegion.worldUnitScale,
    chordLen: ed.reviewRegion.chordLen,
    closed: ed.reviewRegion.closed,
    regionShape: ed.reviewRegion.shape,
    borderStyle: markupReviewBorderStyle.value,
    textBoxWcs: tbWcs,
  });
  inlineMarkupEditor.value = {
    ...ed,
    style: nextStyle,
    params: nextParams,
  };
}

function handleUpdateInlineMarkupText(nextValue: string): void {
  const ed = inlineMarkupEditor.value;
  if (!ed) return;
  ed.value = nextValue;
  if (ed.kind === 'rev-cloud-leader') {
    syncInlineReviewEditorGeometry();
  }
}

function handleSetMarkupReviewBorderStyle(style: MarkupTextBorderStyle): void {
  markupReviewBorderStyle.value = style;
  if (inlineMarkupEditor.value?.kind === 'rev-cloud-leader') {
    syncInlineReviewEditorGeometry();
    void nextTick(() => {
      markupOverlayRef.value?.focusInlineInput();
    });
  }
}

watch(
  [cameraVersion, markupLineWidth],
  () => {
    if (inlineMarkupEditor.value?.kind === 'rev-cloud-leader') {
      syncInlineReviewEditorGeometry();
    }
  },
);

function cancelInlineMarkupEditor(
  commitIfOptional = true,
  options?: { restoreReviewStage2?: boolean },
): void {
  const ed = inlineMarkupEditor.value;
  if (!ed) return;
  if (commitIfOptional && ed.value.trim().length > 0) {
    handleCommitInlineMarkupText();
    return;
  }
  inlineMarkupEditor.value = null;
  if (options?.restoreReviewStage2 && ed.kind === 'rev-cloud-leader' && ed.reviewRegion) {
    markupPendingReviewRegion.value = ed.reviewRegion;
    return;
  }
  if (
    commitIfOptional &&
    ed.persistEmptyOnCancel &&
    ed.kind !== 'rev-cloud-leader' &&
    ed.kind !== 'text'
  ) {
    finalizeNewMarkup(ed.kind, ed.points, ed.anchor, '', {
      docId: ed.docId,
      revId: ed.revId,
      layoutId: ed.layoutId,
      layoutName: ed.layoutName,
      style: ed.style,
      params: ed.params,
    });
  }
}

const MAX_PHOTO_PIN_ATTACHMENTS = 32;
const MAX_PHOTO_PIN_LONG_EDGE_PX = 2048;
const MAX_SNAPSHOT_UPLOAD_BYTES = 8 * 1024 * 1024;
let photoPinComposerGen = 0;

function closePhotoPinComposer(): void {
  photoPinComposerGen += 1;
  const cur = photoPinComposer.value;
  if (cur) {
    for (const f of cur.files) {
      if (f.previewUrl.startsWith('blob:')) {
        URL.revokeObjectURL(f.previewUrl);
      }
    }
    photoPinComposer.value = null;
  }
}

async function convertImageFileToPngBlob(file: File): Promise<Blob> {
  if (typeof document === 'undefined' || typeof URL === 'undefined' || typeof URL.createObjectURL !== 'function') {
    return file;
  }
  const objUrl = URL.createObjectURL(file);
  try {
    const img = await new Promise<HTMLImageElement>((resolve, reject) => {
      const el = new Image();
      el.onload = () => resolve(el);
      el.onerror = () => reject(new Error('Failed to decode selected photo'));
      el.src = objUrl;
    });
    const natW = Math.max(1, img.naturalWidth || img.width || 1);
    const natH = Math.max(1, img.naturalHeight || img.height || 1);
    const longest = Math.max(natW, natH);
    const needsResize = longest > MAX_PHOTO_PIN_LONG_EDGE_PX;
    if (file.type === 'image/png' && !needsResize && file.size <= MAX_SNAPSHOT_UPLOAD_BYTES) {
      return file;
    }
    const encodeAtMaxEdge = async (maxEdge: number): Promise<Blob | null> => {
      const ratio = longest > maxEdge ? maxEdge / longest : 1;
      const canvas = document.createElement('canvas');
      canvas.width = Math.max(1, Math.round(natW * ratio));
      canvas.height = Math.max(1, Math.round(natH * ratio));
      const ctx = canvas.getContext('2d');
      if (!ctx) return null;
      ctx.drawImage(img, 0, 0, canvas.width, canvas.height);
      return new Promise<Blob | null>((resolve) => canvas.toBlob((b) => resolve(b), 'image/png'));
    };
    let pngBlob = await encodeAtMaxEdge(MAX_PHOTO_PIN_LONG_EDGE_PX);
    if (pngBlob && pngBlob.size > MAX_SNAPSHOT_UPLOAD_BYTES) {
      pngBlob = await encodeAtMaxEdge(1280);
    }
    return pngBlob ?? file;
  } catch {
    return file;
  } finally {
    URL.revokeObjectURL(objUrl);
  }
}

async function readFileAsDataUrl(file: File): Promise<string> {
  return new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result ?? ''));
    reader.onerror = () => reject(new Error('Failed to read photo file'));
    reader.readAsDataURL(file);
  });
}

function handlePhotoPinFilesChange(ev: Event): void {
  const input = ev.target as HTMLInputElement | null;
  const comp = photoPinComposer.value;
  if (!input?.files || !comp) return;
  const remaining = Math.max(0, MAX_PHOTO_PIN_ATTACHMENTS - comp.files.length);
  const selected = Array.from(input.files);
  if (selected.length > remaining) {
    errorMessage.value = `单个照片图钉最多支持 ${MAX_PHOTO_PIN_ATTACHMENTS} 张照片`;
  }
  const next = [...comp.files];
  for (const file of selected.slice(0, remaining)) {
    const previewUrl =
      typeof URL !== 'undefined' && typeof URL.createObjectURL === 'function'
        ? URL.createObjectURL(file)
        : '';
    next.push({ file, previewUrl, name: file.name });
  }
  photoPinComposer.value = { ...comp, files: next };
  input.value = '';
}

async function handleConfirmPhotoPinComposer(): Promise<void> {
  const comp = photoPinComposer.value;
  if (!comp || comp.uploading) return;
  const gen = photoPinComposerGen;
  photoPinComposer.value = { ...comp, uploading: true };
  const attachments: AnnotationAttachment[] = [];
  const docId = comp.docId;
  try {
    for (const entry of comp.files.slice(0, MAX_PHOTO_PIN_ATTACHMENTS)) {
      if (componentUnmounted || gen !== photoPinComposerGen) return;
      if (docId && !client.isDisposed() && typeof client.uploadSnapshot === 'function') {
        const pngBlob = await convertImageFileToPngBlob(entry.file);
        if (componentUnmounted || gen !== photoPinComposerGen) return;
        const uploaded = await client.uploadSnapshot(docId, pngBlob);
        if (componentUnmounted || gen !== photoPinComposerGen) return;
        if (uploaded?.snapshotHashHex) {
          attachments.push({
            snapshotHashHex: uploaded.snapshotHashHex,
            caption: entry.name,
          });
          continue;
        }
      }
      const dataUrl = await readFileAsDataUrl(entry.file);
      if (componentUnmounted || gen !== photoPinComposerGen) return;
      if (dataUrl) {
        attachments.push({ imageUrl: dataUrl, caption: entry.name });
      }
    }
    if (componentUnmounted || gen !== photoPinComposerGen) return;
    const caption = comp.caption.trim();
    finalizeNewMarkup('photo-pin', [comp.point], comp.anchor, caption, {
      docId: comp.docId,
      revId: comp.revId,
      layoutId: comp.layoutId,
      layoutName: comp.layoutName,
      style: comp.style,
      attachments,
    });
    if (gen === photoPinComposerGen) {
      closePhotoPinComposer();
    }
  } catch (err) {
    if (componentUnmounted || gen !== photoPinComposerGen) return;
    errorMessage.value = err instanceof Error ? err.message : String(err);
    if (photoPinComposer.value) {
      photoPinComposer.value = { ...photoPinComposer.value, uploading: false };
    }
  }
}

async function handleOpenPhotoLightbox(payload: { item: AnnotationItem; index: number }): Promise<void> {
  const { item, index } = payload;
  const atts = item.attachments ?? [];
  if (atts.length === 0) return;
  const safeIdx = Math.max(0, Math.min(atts.length - 1, index));
  const resolveList = (): Array<{ src: string | null; caption: string }> =>
    atts.map((att, idx) => ({
      src: att.snapshotHashHex
        ? snapshotBlobCache.getCachedUrl(item.docId, att.snapshotHashHex)
        : (att.imageUrl ?? null),
      caption: att.caption || item.contentText || `现场照片 ${idx + 1}`,
    }));
  photoPinLightbox.value = { item, index: safeIdx, urls: resolveList() };
  let fetched = false;
  for (const att of atts) {
    if (att.snapshotHashHex && !snapshotBlobCache.getCachedUrl(item.docId, att.snapshotHashHex)) {
      await snapshotBlobCache.getOrFetch(client, item.docId, att.snapshotHashHex);
      fetched = true;
    }
  }
  if (fetched && photoPinLightbox.value?.item.annotationId === item.annotationId) {
    photoPinLightbox.value = { ...photoPinLightbox.value, urls: resolveList() };
  }
}

function exitMarkupMode(): void {
  lastCloudClickCloseState = null;
  const wasMarkupActive = markupActive.value || markupSubPanelOpen.value || markupListOpen.value;
  clearMarkupDraft();
  cancelInlineMarkupEditor(true);
  closePhotoPinComposer();
  stampPickerOpen.value = false;
  const activeDragExit = markupManager.getActiveGripDrag();
  if (markupManager.cancelGripDrag()) {
    if (activeDragExit) {
      const serverId = resolveAnnotationServerId(activeDragExit.annotationId);
      if (!serverId.startsWith('local-ann-')) {
        collabClient?.sendGripDrag(serverId, { params: [] }, false);
      }
    }
    flushAfterGripDragEnded(activeDragExit?.annotationId ?? null, false);
    markupVersion.value += 1;
  }
  markupGripPointerId = null;
  clearMobileDisplacedIf('markup');
  mobileDisplacedMarkupSubPanel.value = false;
  markupActive.value = false;
  markupSubPanelOpen.value = false;
  markupListOpen.value = false;
  activeTool.value = 'pan';
  windowZoomRect.value = null;
  if (viewer && !viewer.isDisposed()) {
    viewer.setTool('pan');
  }
  if (wasMarkupActive) {
    blurExitedRailFocus('markup');
  }
}

function handleToggleMarkupMode(): void {
  if (markupActive.value) {
    activeView.value = 'workbench';
    if (activeLeftOverlay.value !== null) {
      if (searchPanelOpen.value) {
        closeSearchPanel();
      }
      if (bookmarkPanelOpen.value) {
        closeBookmarkPanel();
      }
      markupSubPanelOpen.value = true;
      return;
    }
    if (isNarrowMobile.value && (activeWorkbenchPanel.value !== null || identityPopoverOpen.value)) {
      activeWorkbenchPanel.value = null;
      identityPopoverOpen.value = false;
      markupSubPanelOpen.value = true;
      return;
    }
    markupSubPanelOpen.value = !markupSubPanelOpen.value;
    if (!markupSubPanelOpen.value) {
      stampPickerOpen.value = false;
    }
    return;
  }
  if (searchPanelOpen.value) {
    closeSearchPanel();
  }
  if (bookmarkPanelOpen.value) {
    closeBookmarkPanel();
  }
  if (measureActive.value) {
    exitMeasureMode();
  }
  compareRequestSeq += 1;
  compareUploadIntentSeq += 1;
  pendingCompareFileOpen = false;
  if (compareMode.value !== 'none' || comparePanelOpen.value) {
    handleExitCompareOverlay();
  }
  if (registrationWizard.value?.active) {
    cancelRegistrationWizard();
  }
  if (activeTool.value === 'zoom-window') {
    activeTool.value = 'pan';
    windowZoomRect.value = null;
    viewer?.setTool('pan');
    blurExitedRailFocus('zoom-window');
  }
  activeView.value = 'workbench';
  selectedMeasureId.value = null;
  measureSelectionCapsuleActive.value = false;
  markupActive.value = true;
  markupSubPanelOpen.value = true;
  activeWorkbenchPanel.value =
    markupLedgerPreferredOpen.value && !isNarrowMobile.value ? 'markup' : null;
}

function handleSetMarkupLedgerOpen(open: boolean): void {
  markupLedgerPreferredOpen.value = open;
  markupListOpen.value = open;
}

function handleCloseMarkupLedger(): void {
  markupLedgerPreferredOpen.value = false;
  markupListOpen.value = false;
}

function handleSetMarkupKind(kind: MarkupKind): void {
  lastCloudClickCloseState = null;
  clearMarkupDraft();
  cancelInlineMarkupEditor();
  markupKind.value = STITCH_MARKUP_UI_KINDS.has(kind) ? kind : 'rev-cloud-poly';
}

function handleSetMarkupColor(color: MarkupSemanticColor): void {
  if (isReviewStage2.value) {
    markupReviewTextColor.value = color;
    if (inlineMarkupEditor.value?.kind === 'rev-cloud-leader') {
      syncInlineReviewEditorGeometry();
      void nextTick(() => {
        markupOverlayRef.value?.focusInlineInput();
      });
    }
    return;
  }
  markupColor.value = color;
}

function handleSetMarkupReviewShape(shape: MarkupReviewRegionShape): void {
  if (shape === markupReviewShape.value) {
    if (inlineMarkupEditor.value?.kind === 'rev-cloud-leader') {
      void nextTick(() => {
        markupOverlayRef.value?.focusInlineInput();
      });
    }
    return;
  }
  markupReviewShape.value = shape;
  // P1-2: During Stage-3 text editing, apply new shape to the NEXT review region without committing or discarding active text.
  if (inlineMarkupEditor.value?.kind === 'rev-cloud-leader') {
    void nextTick(() => {
      markupOverlayRef.value?.focusInlineInput();
    });
    return;
  }
  clearMarkupDraft();
  cancelInlineMarkupEditor(false);
}

function markAnnotationLocallyDeleted(annotationId: string): void {
  locallyDeletedAnnotationIds.add(annotationId);
  const serverId = resolveAnnotationServerId(annotationId);
  if (serverId) locallyDeletedAnnotationIds.add(serverId);
  const root = getAnnotationChainRoot(annotationId);
  if (root) locallyDeletedAnnotationIds.add(root);
}

function unmarkAnnotationLocallyDeleted(annotationId: string): void {
  locallyDeletedAnnotationIds.delete(annotationId);
  const serverId = resolveAnnotationServerId(annotationId);
  if (serverId) locallyDeletedAnnotationIds.delete(serverId);
  const root = getAnnotationChainRoot(annotationId);
  if (root) locallyDeletedAnnotationIds.delete(root);
}

function handleDeleteMarkupById(annotationId: string): void {
  const item = markupManager.get(annotationId);
  if (!canEditOrDeleteMarkup(item)) return;
  markAnnotationLocallyDeleted(annotationId);
  markupManager.remove(annotationId, true);
  if (selectedMarkupId.value === annotationId) {
    selectedMarkupId.value = null;
  }
  markupVersion.value += 1;
  persistDeletedAnnotation(annotationId);
}

function handleSelectionCapsuleDetail(item: AnnotationItem): void {
  if (item.kind === 'photo-pin' && (item.attachments?.length ?? 0) > 0) {
    void handleOpenPhotoLightbox({ item, index: 0 });
    return;
  }
  // Ensure any active ledger filter that would hide the selected item is widened cleanly.
  const isResolvedStatus = item.status === 'resolved' || item.status === 'closed';
  if (
    (markupQuickFilter.value === 'open' && isResolvedStatus) ||
    (markupQuickFilter.value === 'resolved' && !isResolvedStatus)
  ) {
    markupQuickFilter.value = 'all';
  }
  const f = markupListFilters.value;
  const itemDrift = item.drift?.state ?? (item.anchor.mode === 'entity' ? 'intact' : 'manual_wcs');
  const assigneeNeedle = f.assignee.trim().toLowerCase();
  const matchesAssignee =
    !assigneeNeedle || `${item.assignee} ${item.authorName}`.toLowerCase().includes(assigneeNeedle);
  if (
    (f.status !== 'all' && f.status !== item.status) ||
    (f.severity !== 'all' && f.severity !== item.severity) ||
    (f.drift !== 'all' && f.drift !== itemDrift) ||
    !matchesAssignee
  ) {
    markupListFilters.value = {
      status: f.status !== 'all' && f.status !== item.status ? 'all' : f.status,
      severity: f.severity !== 'all' && f.severity !== item.severity ? 'all' : f.severity,
      drift: f.drift !== 'all' && f.drift !== itemDrift ? 'all' : f.drift,
      assignee: matchesAssignee ? f.assignee : '',
    };
  }
  measureSelectionCapsuleActive.value = false;
  selectedMarkupId.value = item.annotationId;
  markupManager.select(item.annotationId);
  markupLedgerPreferredOpen.value = true;
  markupListOpen.value = true;
  markupVersion.value += 1;
}

function handleToggleMarkupsVisible(): void {
  const nextVisible = !markupsVisible.value;
  if (!nextVisible) {
    selectedMarkupId.value = null;
    markupManager.select(null);
    const activeDrag = markupManager.getActiveGripDrag();
    if (markupManager.cancelGripDrag()) {
      markupGripPointerId = null;
      if (activeDrag) {
        const serverId = resolveAnnotationServerId(activeDrag.annotationId);
        if (!serverId.startsWith('local-ann-')) {
          collabClient?.sendGripDrag(serverId, { params: [] }, false);
        }
      }
      flushAfterGripDragEnded(activeDrag?.annotationId ?? null, false);
    }
  }
  markupsVisible.value = nextVisible;
  markupManager.setVisible(markupsVisible.value);
  markupVersion.value += 1;
}

function handleToggleBookmarkPanel(): void {
  if (bookmarkPanelOpen.value) {
    closeBookmarkPanel();
  } else {
    openBookmarkPanel();
  }
}

function getViewportClipPolygonWcs(viewportId: number): readonly [number, number][] | null {
  if (!viewer || viewer.isDisposed()) return null;
  return viewer.getViewportClipPolygonWcs(viewportId);
}

function isPointInViewportWcs(viewportId: number, wx: number, wy: number): boolean {
  if (viewportId <= 0) return true;
  const poly = getViewportClipPolygonWcs(viewportId);
  if (!poly || poly.length < 3) return true;
  let inside = false;
  for (let i = 0, j = poly.length - 1; i < poly.length; j = i++) {
    const xi = poly[i]![0];
    const yi = poly[i]![1];
    const xj = poly[j]![0];
    const yj = poly[j]![1];
    const intersects = yi > wy !== yj > wy && wx < ((xj - xi) * (wy - yi)) / (yj - yi + 1e-18) + xi;
    if (intersects) inside = !inside;
  }
  return inside;
}

function canEditOrDeleteMarkup(item: AnnotationItem | null | undefined): boolean {
  if (!item) return false;
  if (canManageAnnotation.value) return true;
  if (canReplyAnnotation.value) {
    return Boolean(reviewerSub.value) && item.authorSub === reviewerSub.value;
  }
  return false;
}

const canDeleteSelectedMarkup = computed<boolean>(() => {
  void markupVersion.value;
  if (!selectedMarkupId.value) return false;
  return canEditOrDeleteMarkup(markupManager.get(selectedMarkupId.value));
});

function getAnnotationChainRoot(id: string): string {
  return annotationChainRootById.get(id) ?? id;
}

function resolveAnnotationServerId(id: string): string {
  return annotationServerIdByLocal.get(id) ?? id;
}

function enqueueAnnotationMutation(id: string, task: () => Promise<void>): void {
  const root = getAnnotationChainRoot(id);
  annotationPendingCount.set(root, (annotationPendingCount.get(root) ?? 0) + 1);
  const prev = annotationMutationChains.get(root) ?? Promise.resolve();
  const next = prev
    .catch(() => {})
    .then(task)
    .finally(() => {
      const rem = (annotationPendingCount.get(root) ?? 1) - 1;
      if (rem <= 0) {
        annotationPendingCount.delete(root);
        annotationFaultedChains.delete(root);
      } else {
        annotationPendingCount.set(root, rem);
      }
      if (annotationMutationChains.get(root) === next) {
        annotationMutationChains.delete(root);
      }
    });
  annotationMutationChains.set(root, next);
}

function getBookmarkChainRoot(id: string): string {
  return bookmarkChainRootById.get(id) ?? id;
}

function resolveBookmarkServerId(id: string): string {
  return bookmarkServerIdByLocal.get(id) ?? id;
}

function enqueueBookmarkMutation(id: string, task: () => Promise<void>): void {
  const root = getBookmarkChainRoot(id);
  const prev = bookmarkMutationChains.get(root) ?? Promise.resolve();
  const next = prev
    .catch(() => {})
    .then(task)
    .finally(() => {
      if (bookmarkMutationChains.get(root) === next) {
        bookmarkMutationChains.delete(root);
      }
    });
  bookmarkMutationChains.set(root, next);
}

function makeLayoutEpochKey(docId: string, layoutName: string): string {
  return `${docId}\u0000${layoutName}`;
}

function surfaceMarkupApiError(
  err: unknown,
  originDocId?: string,
  originLayoutName?: string,
): void {
  const msg = err instanceof Error ? err.message : String(err);
  errorMessage.value = msg;
  if (
    !originDocId ||
    (activeDrawing.value?.docId === originDocId &&
      (!originLayoutName || activeLayoutName.value === originLayoutName))
  ) {
    void syncMarkupsAndBookmarksForActiveLayout();
  }
}

interface MarkupOriginOverride {
  docId: string | null;
  revId?: string | undefined;
  layoutId?: string | undefined;
  layoutName: string;
  style: MarkupStyle;
  params?: number[] | undefined;
  attachments?: AnnotationAttachment[] | undefined;
}

function persistCreatedAnnotation(
  localItem: AnnotationItem,
  originOverride?: { docId?: string | null; revId?: string | undefined; layoutId?: string | undefined },
): void {
  const docId =
    originOverride?.docId !== undefined ? originOverride.docId : (activeDrawing.value?.docId ?? null);
  if (!docId || client.isDisposed()) return;
  const revId =
    originOverride?.revId !== undefined
      ? originOverride.revId
      : (activeDrawing.value?.revId ?? undefined);
  const layoutId =
    originOverride?.layoutId !== undefined
      ? originOverride.layoutId
      : (activeLayout.value?.layoutId ?? undefined);
  const layoutName = localItem.layoutName;
  const layoutKey = makeLayoutEpochKey(docId, layoutName);
  const enqueuedEpoch = clearEpochByLayout.get(layoutKey) ?? 0;
  // Capture any active Clear All barrier at enqueue time so post-clear POSTs wait for bulk DELETE
  // without ever deadlocking pre-clear chains that the barrier itself is awaiting.
  const preClearBarrier = clearBarrierByLayout.get(layoutKey) ?? null;
  const localId = localItem.annotationId;
  unmarkAnnotationLocallyDeleted(localId);
  const root = getAnnotationChainRoot(localId);
  annotationChainRootById.set(localId, root);
  annotationChainLayoutKey.set(root, layoutKey);
  annotationChainDocId.set(root, docId);
  annotationChainEpoch.set(root, enqueuedEpoch);

  enqueueAnnotationMutation(localId, async () => {
    if (preClearBarrier) {
      await preClearBarrier.catch(() => {});
    }
    if (client.isDisposed()) return;
    if ((clearEpochByLayout.get(layoutKey) ?? 0) !== enqueuedEpoch) return;
    try {
      const payload: Parameters<XCadClient['createAnnotation']>[1] = {
        layoutName,
        kind: localItem.kind,
        anchor: localItem.anchor,
        geometry: localItem.geometry,
        style: localItem.style,
        contentText: localItem.contentText,
        severity: localItem.severity,
        assignee: localItem.assignee,
      };
      if (revId) payload.revId = revId;
      if (layoutId) payload.layoutId = layoutId;
      if (localItem.attachments && localItem.attachments.length > 0) {
        payload.attachments = localItem.attachments;
      }
      const saved = await client.createAnnotation(docId, payload);
      if (saved && saved.annotationId) {
        annotationServerIdByLocal.set(localId, saved.annotationId);
        annotationChainRootById.set(saved.annotationId, root);
        annotationLastLocalAckedRev.set(saved.annotationId, saved.itemRev);
        if (locallyDeletedAnnotationIds.has(localId) || locallyDeletedAnnotationIds.has(root)) {
          locallyDeletedAnnotationIds.add(saved.annotationId);
        }
        // Always rebind history scopes for open docs (rebindAnnotationId never mutates items when absent).
        if (!closedDocIds.has(docId)) {
          const didRebind = markupManager.rebindAnnotationId(localId, saved);
          if (didRebind && activeDrawing.value?.docId === docId && activeLayoutName.value === layoutName) {
            selectedMarkupId.value = markupManager.getSelectedId();
            markupVersion.value += 1;
          }
          if (didRebind && !locallyDeletedAnnotationIds.has(saved.annotationId)) {
            void scheduleProblemSnapshotUpload(docId, saved);
          }
        }
      }
    } catch (err) {
      annotationFaultedChains.add(root);
      surfaceMarkupApiError(err, docId, layoutName);
    }
  });
}

function summarizeConflictPatch(
  fields: readonly string[],
  pendingAction: ConflictPendingAction | null,
  latest: AnnotationItem,
): { localSummary: string; remoteSummary: string } {
  const localParts: string[] = [];
  const remoteParts: string[] = [];
  const localPatch = pendingAction?.kind === 'patch' ? pendingAction.patch : null;
  if (pendingAction?.kind === 'reply') {
    localParts.push(`回复「${pendingAction.body.slice(0, 24)}」`);
  }
  for (const field of fields) {
    if (field === 'content_text') {
      if (localPatch?.contentText !== undefined) localParts.push(`内容「${localPatch.contentText}」`);
      remoteParts.push(`内容「${latest.contentText}」`);
    } else if (field === 'status') {
      const localStatus =
        pendingAction?.kind === 'reply'
          ? pendingAction.statusTransition
          : localPatch?.status;
      if (localStatus) localParts.push(`状态 ${localStatus}`);
      remoteParts.push(`状态 ${latest.status}`);
    } else if (field === 'severity') {
      if (localPatch?.severity !== undefined) localParts.push(`严重度 ${localPatch.severity}`);
      remoteParts.push(`严重度 ${latest.severity}`);
    } else if (field === 'assignee') {
      if (localPatch?.assignee !== undefined) localParts.push(`责任人 ${localPatch.assignee || '未指派'}`);
      remoteParts.push(`责任人 ${latest.assignee || '未指派'}`);
    } else if (field === 'geometry') {
      localParts.push('几何位置已调整');
      remoteParts.push(`几何版本 r${latest.itemRev}`);
    } else if (field === 'style') {
      localParts.push('样式已调整');
      remoteParts.push(`样式颜色 ${latest.style.color}`);
    } else {
      localParts.push(field);
      remoteParts.push(`${field} (r${latest.itemRev})`);
    }
  }
  return {
    localSummary: localParts.join('，') || '本地修改',
    remoteSummary: remoteParts.join('，') || `远端最新 r${latest.itemRev}`,
  };
}

function surfaceConflictError(
  docId: string,
  layoutName: string,
  annotationId: string,
  err: AnnotationConflictError,
  pendingAction: ConflictPendingAction | null,
): void {
  if (activeDrawing.value?.docId !== docId || activeLayoutName.value !== layoutName) {
    return;
  }
  if (err.deleted) {
    markupManager.remove(annotationId, false);
    if (selectedMarkupId.value === annotationId) {
      selectedMarkupId.value = null;
    }
    markupVersion.value += 1;
    conflictBanner.value = {
      docId,
      layoutName,
      annotationId,
      message: '该批注已被其他协作者删除，无法提交本地修改。',
      conflictingFields: [],
      deleted: true,
      latest: err.latest,
      pendingAction: null,
      localSummary: '',
      remoteSummary: '已删除',
    };
    return;
  }
  const { localSummary, remoteSummary } = summarizeConflictPatch(
    err.conflictingFields,
    pendingAction,
    err.latest,
  );
  conflictBanner.value = {
    docId,
    layoutName,
    annotationId,
    message: `批注并发修改冲突（${err.conflictingFields.join(', ') || '同字段'}）`,
    conflictingFields: err.conflictingFields,
    deleted: false,
    latest: err.latest,
    pendingAction,
    localSummary,
    remoteSummary,
  };
}

function reconcileConflictRemoteLatest(c: ConflictBannerState): void {
  if (c.deleted) return;
  const prevAck = annotationLastLocalAckedRev.get(c.latest.annotationId) ?? 0;
  if (c.latest.itemRev > prevAck) {
    annotationLastLocalAckedRev.set(c.latest.annotationId, c.latest.itemRev);
  }
  if (activeDrawing.value?.docId === c.docId && activeLayoutName.value === c.layoutName) {
    const cur = markupManager.get(c.latest.annotationId);
    // Never resurrect a deleted annotation or roll back a newer WS update received while banner was open.
    if (!cur || cur.itemRev > c.latest.itemRev) {
      return;
    }
    const merged = !c.latest.drift && cur.drift ? { ...c.latest, drift: cur.drift } : c.latest;
    markupManager.upsert(merged, false);
    markupVersion.value += 1;
  }
}

function handleConflictKeepRemote(): void {
  const c = conflictBanner.value;
  conflictBanner.value = null;
  if (!c) return;
  reconcileConflictRemoteLatest(c);
}

function handleDismissConflictBanner(): void {
  const c = conflictBanner.value;
  conflictBanner.value = null;
  if (!c) return;
  reconcileConflictRemoteLatest(c);
}

async function handleConflictOverwriteLocal(): Promise<void> {
  const c = conflictBanner.value;
  conflictBanner.value = null;
  if (!c || c.deleted || !c.pendingAction || client.isDisposed()) return;
  try {
    if (c.pendingAction.kind === 'reply') {
      const action = c.pendingAction;
      addSubmittingReplyId(c.annotationId);
      try {
        const res = await client.addAnnotationReply(c.docId, c.annotationId, {
          body: action.body,
          ...(action.statusTransition ? { statusTransition: action.statusTransition } : {}),
          baseRev: c.latest.itemRev,
        });
        clearSubmittedReplyDraft([c.annotationId, res.annotation.annotationId], action.body);
        action.onSuccess?.();
        if (action.statusTransition) {
          const prevAck = annotationLastLocalAckedRev.get(res.annotation.annotationId) ?? 0;
          if (res.annotation.itemRev > prevAck) {
            annotationLastLocalAckedRev.set(res.annotation.annotationId, res.annotation.itemRev);
          }
        }
        if (activeDrawing.value?.docId === c.docId && activeLayoutName.value === c.layoutName) {
          const cur = markupManager.get(res.annotation.annotationId);
          const merged = cur?.drift ? { ...res.annotation, drift: cur.drift } : res.annotation;
          markupManager.upsert(merged, false);
          markupVersion.value += 1;
        }
      } finally {
        removeSubmittingReplyId(c.annotationId);
      }
      return;
    }

    const updated = await client.patchAnnotation(c.docId, c.annotationId, {
      baseRev: c.latest.itemRev,
      patch: c.pendingAction.patch,
    });
    annotationLastLocalAckedRev.set(updated.annotationId, updated.itemRev);
    if (activeDrawing.value?.docId === c.docId && activeLayoutName.value === c.layoutName) {
      const cur = markupManager.get(updated.annotationId);
      const merged = cur?.drift ? { ...updated, drift: cur.drift } : updated;
      markupManager.upsert(merged, false);
      markupVersion.value += 1;
    }
  } catch (err) {
    if (err instanceof AnnotationConflictError) {
      surfaceConflictError(c.docId, c.layoutName, c.annotationId, err, c.pendingAction);
    } else {
      surfaceMarkupApiError(err, c.docId, c.layoutName);
    }
  }
}

async function scheduleProblemSnapshotUpload(docId: string, saved: AnnotationItem): Promise<void> {
  if (
    client.isDisposed() ||
    closedDocIds.has(docId) ||
    !viewer ||
    viewer.isDisposed() ||
    saved.snapshotHashHex
  ) {
    return;
  }
  const activeViewer = viewer;
  const targetLayoutName = saved.layoutName;
  const targetRevId = saved.createdRevId;
  const tess = markupManager.tessellate(saved);
  const [ax, ay] = saved.anchor.anchorWcs;
  const fallbackSpan = Math.max(1e-3, currentMarkupWorldScale() * 6);
  const bboxWcs: [number, number, number, number] =
    tess?.bboxWcs ??
    saved.anchor.entityBboxWcs ?? [
      ax - fallbackSpan,
      ay - fallbackSpan,
      ax + fallbackSpan,
      ay + fallbackSpan,
    ];

  try {
    const result = await captureAnnotationProblemSnapshot({
      docId,
      annotationId: saved.annotationId,
      bboxWcs,
      waitForRegionTilesReady: (bbox, maxMs) => activeViewer.waitForRegionTilesReady(bbox, maxMs),
      renderCropPng: async (w, h) => {
        if (
          activeViewer.isDisposed() ||
          activeDrawing.value?.docId !== docId ||
          activeLayoutName.value !== targetLayoutName ||
          (targetRevId && activeDrawing.value?.revId !== targetRevId)
        ) {
          return null;
        }
        // Flush one bounded animation frame & redraw markup overlay so backgrounded tabs never hang.
        if (typeof requestAnimationFrame === 'function') {
          await Promise.race([
            new Promise<void>((resolve) => requestAnimationFrame(() => resolve())),
            new Promise<void>((resolve) => setTimeout(resolve, 50)),
          ]);
        }
        if (
          activeViewer.isDisposed() ||
          activeDrawing.value?.docId !== docId ||
          activeLayoutName.value !== targetLayoutName ||
          (targetRevId && activeDrawing.value?.revId !== targetRevId)
        ) {
          return null;
        }
        activeViewer.renderNow();
        markupOverlayRef.value?.redraw();
        return cropCanvasesForBboxToPng(
          activeViewer.getCanvasElement(),
          markupOverlayRef.value?.getCanvasElement() ?? null,
          activeViewer.getCamera(),
          bboxWcs,
          w,
          h,
        );
      },
      client,
      getLiveBaseRev: () =>
        Math.max(
          markupManager.get(saved.annotationId)?.itemRev ?? 1,
          annotationLastLocalAckedRev.get(saved.annotationId) ?? 1,
          saved.itemRev,
        ),
      isCancelled: () =>
        closedDocIds.has(docId) ||
        client.isDisposed() ||
        locallyDeletedAnnotationIds.has(saved.annotationId),
    });
    if (
      result &&
      !closedDocIds.has(docId) &&
      !locallyDeletedAnnotationIds.has(saved.annotationId) &&
      !locallyDeletedAnnotationIds.has(result.annotation.annotationId)
    ) {
      // Do NOT advance annotationLastLocalAckedRev from background snapshot PATCH:
      // snapshot is an independent field group and advancing ackedRev would mask mid-drag geometry 409s.
      if (
        activeDrawing.value?.docId === docId &&
        activeLayoutName.value === targetLayoutName &&
        (!targetRevId || activeDrawing.value?.revId === targetRevId)
      ) {
        const cur = markupManager.get(result.annotation.annotationId);
        if (cur) {
          const hasUnackedLocalEdits =
            (annotationPendingCount.get(getAnnotationChainRoot(cur.annotationId)) ?? 0) > 0 ||
            conflictBanner.value?.annotationId === cur.annotationId;
          markupManager.upsert(
            {
              ...cur,
              snapshotHashHex: result.snapshot.snapshotHashHex,
              ...(hasUnackedLocalEdits
                ? {}
                : {
                    itemRev: Math.max(cur.itemRev, result.annotation.itemRev),
                    updatedAtMs: Math.max(cur.updatedAtMs, result.annotation.updatedAtMs),
                  }),
            },
            false,
          );
          markupVersion.value += 1;
        }
      }
    }
  } catch {
    // Non-blocking background snapshot archive: never disrupt markup drawing or grip drags.
  }
}

function persistPatchedAnnotation(
  annotationId: string,
  fallbackBaseRev: number,
  patch: ConflictPendingPatch,
): void {
  const docId = activeDrawing.value?.docId;
  if (!docId || client.isDisposed()) return;
  const layoutName = activeLayoutName.value;
  const layoutKey = makeLayoutEpochKey(docId, layoutName);
  const enqueuedEpoch = clearEpochByLayout.get(layoutKey) ?? 0;
  const root = getAnnotationChainRoot(annotationId);
  annotationChainLayoutKey.set(root, layoutKey);
  annotationChainDocId.set(root, docId);
  annotationChainEpoch.set(root, enqueuedEpoch);

  enqueueAnnotationMutation(annotationId, async () => {
    if (client.isDisposed()) return;
    if ((clearEpochByLayout.get(layoutKey) ?? 0) !== enqueuedEpoch) return;
    if (annotationFaultedChains.has(root)) return;
    const serverId = resolveAnnotationServerId(annotationId);
    if (serverId.startsWith('local-ann-')) return;
    const ackedRev = annotationLastLocalAckedRev.get(serverId) ?? 0;
    const liveBaseRev = Math.max(fallbackBaseRev, ackedRev);
    try {
      const updated = await client.patchAnnotation(docId, serverId, {
        baseRev: liveBaseRev,
        patch,
      });
      if (updated && updated.annotationId) {
        annotationLastLocalAckedRev.set(updated.annotationId, updated.itemRev);
        if (activeDrawing.value?.docId === docId && activeLayoutName.value === layoutName) {
          // Avoid clobbering newer queued local edits: only overwrite geometry when this is the tail mutation.
          const pending = annotationPendingCount.get(root) ?? 0;
          const cur = markupManager.get(updated.annotationId);
          if (cur && pending > 1) {
            markupManager.upsert(
              { ...cur, itemRev: updated.itemRev, updatedAtMs: updated.updatedAtMs },
              false,
            );
          } else if (cur) {
            markupManager.upsert(
              cur.drift ? { ...updated, drift: cur.drift } : updated,
              false,
            );
          }
          markupVersion.value += 1;
        }
      }
    } catch (err) {
      annotationFaultedChains.add(root);
      if (err instanceof AnnotationConflictError) {
        surfaceConflictError(docId, layoutName, serverId, err, { kind: 'patch', patch });
      } else {
        surfaceMarkupApiError(err, docId, layoutName);
      }
    }
  });
}

function persistDeletedAnnotation(annotationId: string): void {
  markAnnotationLocallyDeleted(annotationId);
  const docId = activeDrawing.value?.docId;
  if (!docId || client.isDisposed()) return;
  const layoutName = activeLayoutName.value;
  const layoutKey = makeLayoutEpochKey(docId, layoutName);
  const enqueuedEpoch = clearEpochByLayout.get(layoutKey) ?? 0;
  const root = getAnnotationChainRoot(annotationId);
  annotationChainLayoutKey.set(root, layoutKey);
  annotationChainDocId.set(root, docId);
  annotationChainEpoch.set(root, enqueuedEpoch);

  enqueueAnnotationMutation(annotationId, async () => {
    if (client.isDisposed()) return;
    if ((clearEpochByLayout.get(layoutKey) ?? 0) !== enqueuedEpoch) return;
    const serverId = resolveAnnotationServerId(annotationId);
    if (serverId.startsWith('local-ann-')) return;
    try {
      await client.deleteAnnotation(docId, serverId);
    } catch (err) {
      unmarkAnnotationLocallyDeleted(annotationId);
      locallyDeletedAnnotationIds.delete(serverId);
      surfaceMarkupApiError(err, docId, layoutName);
    }
  });
}

function finalizeNewMarkup(
  kind: MarkupKind,
  points: ReadonlyArray<readonly [number, number]>,
  anchor: MarkupAnchor,
  contentText = '',
  origin?: MarkupOriginOverride,
): AnnotationItem {
  const targetDocId = origin ? origin.docId : (activeDrawing.value?.docId ?? null);
  const targetRevId = origin ? origin.revId : (activeDrawing.value?.revId ?? undefined);
  const targetLayoutId = origin ? origin.layoutId : (activeLayout.value?.layoutId ?? undefined);
  const targetLayoutName = origin ? origin.layoutName : activeLayoutName.value;
  const style = origin ? origin.style : buildCurrentMarkupStyle();
  const optChordLen =
    kind === 'rev-cloud-rect'
      ? currentMarkupCloudChordLen(32)
      : kind === 'rev-cloud-poly'
        ? currentMarkupCloudChordLen(28)
        : undefined;
  const params =
    origin?.params ??
    buildMarkupParams(kind, points, {
      worldUnitScale: currentMarkupWorldScale(),
      bordered: markupTextBordered,
      stampPreset: stampPreset.value,
      ...(optChordLen !== undefined ? { chordLen: optChordLen } : {}),
    });
  const item = createLocalAnnotation({
    annotationId: `local-ann-${Date.now()}-${localMarkupSeq++}`,
    docId: targetDocId ?? 'local-doc',
    createdRevId: targetRevId ?? 'local',
    anchoredRevId: targetRevId ?? 'local',
    layoutName: targetLayoutName,
    kind,
    params,
    anchor,
    style,
    contentText,
    ...(origin?.attachments && origin.attachments.length > 0
      ? { attachments: origin.attachments }
      : {}),
    authorSub: reviewerSub.value,
    authorName: reviewerName.value,
    authorRole: reviewerRoleLabel.value ?? '',
  });
  const isCurrentScene =
    targetDocId === (activeDrawing.value?.docId ?? null) &&
    targetLayoutName === activeLayoutName.value;
  if (isCurrentScene) {
    markupManager.upsert(item, true);
    selectedMarkupId.value = item.annotationId;
    markupManager.select(item.annotationId);
    markupVersion.value += 1;
  }
  persistCreatedAnnotation(item, {
    docId: targetDocId,
    revId: targetRevId,
    layoutId: targetLayoutId,
  });
  return item;
}

function openInlineTextDraft(
  kind: MarkupKind,
  points: ReadonlyArray<readonly [number, number]>,
  anchor: MarkupAnchor,
  worldPos: [number, number],
  persistEmptyOnCancel: boolean,
  reviewRegion?: PendingReviewRegionState,
): void {
  // Flush any prior optional leader draft before opening a new editor; pure text drafts cancel cleanly.
  cancelInlineMarkupEditor(true);
  const copiedPts = points.map((p) => [p[0], p[1]] as [number, number]);
  const style: MarkupStyle = reviewRegion
    ? {
        ...reviewRegion.style,
        color: reviewRegion.colorKey,
        lineWidthPx: markupLineWidth.value,
        regionShape: reviewRegion.shape,
        borderStyle: markupReviewBorderStyle.value,
        textColor: markupReviewTextColor.value,
        closed: reviewRegion.closed,
      }
    : buildCurrentMarkupStyle();
  const worldTextH = style.worldTextHeight ?? currentMarkupWorldTextHeight(18);
  const params = reviewRegion
    ? buildMarkupParams('rev-cloud-leader', reviewRegion.points, {
        worldUnitScale: reviewRegion.worldUnitScale,
        chordLen: reviewRegion.chordLen,
        closed: reviewRegion.closed,
        regionShape: reviewRegion.shape,
        borderStyle: markupReviewBorderStyle.value,
        textBoxWcs: computeMarkupTextBoxWcs('审图意见', worldPos, currentMarkupCameraScale(), worldTextH),
      })
    : buildMarkupParams(kind, copiedPts, {
        worldUnitScale: currentMarkupWorldScale(),
        bordered: markupTextBordered,
        stampPreset: stampPreset.value,
      });
  inlineMarkupEditor.value = {
    kind,
    points: copiedPts,
    params,
    anchor,
    style,
    docId: activeDrawing.value?.docId ?? null,
    revId: activeDrawing.value?.revId ?? undefined,
    layoutId: activeLayout.value?.layoutId ?? undefined,
    layoutName: activeLayoutName.value,
    persistEmptyOnCancel,
    worldPos,
    value: '',
    placeholder:
      kind === 'text'
        ? '输入批注文字'
        : kind === 'rev-cloud-leader'
          ? '输入审图意见'
          : '输入引线说明（可选）',
    ...(reviewRegion ? { reviewRegion } : {}),
  };
}

function handleCommitInlineMarkupText(): void {
  const ed = inlineMarkupEditor.value;
  if (!ed) return;
  const text = ed.value.trim();
  // F14: never commit dummy '批注文字' or empty review callout box
  if (ed.kind === 'text' && text.length === 0) {
    inlineMarkupEditor.value = null;
    return;
  }
  if (ed.kind === 'rev-cloud-leader' && text.length === 0) {
    inlineMarkupEditor.value = null;
    if (ed.reviewRegion) {
      markupPendingReviewRegion.value = ed.reviewRegion;
    }
    flashMarkupTransientHint('请输入审图意见后再按 Enter 确认');
    return;
  }
  inlineMarkupEditor.value = null;
  const finalText = text;
  const worldTextH = ed.style.worldTextHeight ?? currentMarkupWorldTextHeight(18);
  let finalParams = ed.params;
  if (ed.kind === 'text') {
    const tightBox = computeMarkupTextBoxWcs(
      finalText,
      ed.worldPos,
      currentMarkupCameraScale(),
      worldTextH,
      { padded: false, anchorMode: 'top-left' },
    );
    finalParams = [tightBox[0], tightBox[1], tightBox[2], tightBox[3], 0];
  } else if (ed.kind === 'rev-cloud-leader' && ed.reviewRegion) {
    const tbWcs = computeMarkupTextBoxWcs(
      finalText,
      ed.worldPos,
      currentMarkupCameraScale(),
      worldTextH,
    );
    finalParams = buildMarkupParams('rev-cloud-leader', ed.reviewRegion.points, {
      worldUnitScale: ed.reviewRegion.worldUnitScale,
      chordLen: ed.reviewRegion.chordLen,
      closed: ed.reviewRegion.closed,
      regionShape: ed.reviewRegion.shape,
      borderStyle: ed.style.borderStyle ?? markupReviewBorderStyle.value,
      textBoxWcs: tbWcs,
    });
  }
  finalizeNewMarkup(ed.kind, ed.points, ed.anchor, finalText, {
    docId: ed.docId,
    revId: ed.revId,
    layoutId: ed.layoutId,
    layoutName: ed.layoutName,
    style: ed.style,
    params: finalParams,
  });
}

function handleDeleteSelectedMarkup(): void {
  if (!selectedMarkupId.value || !canDeleteSelectedMarkup.value) return;
  const id = selectedMarkupId.value;
  markAnnotationLocallyDeleted(id);
  markupManager.remove(id, true);
  selectedMarkupId.value = null;
  markupVersion.value += 1;
  persistDeletedAnnotation(id);
}

function handleConfirmClearAllMarkups(): void {
  clearMarkupsDialogOpen.value = false;
  if (!canManageAnnotation.value) return;
  const layoutName = activeLayoutName.value;
  locallyDeletedAnnotationIds.clear();
  markupManager.clearLayout(layoutName);
  selectedMarkupId.value = null;
  markupVersion.value += 1;
  const docId = activeDrawing.value?.docId;
  if (docId && !client.isDisposed()) {
    const layoutKey = makeLayoutEpochKey(docId, layoutName);
    const nextEpoch = (clearEpochByLayout.get(layoutKey) ?? 0) + 1;
    clearEpochByLayout.set(layoutKey, nextEpoch);
    pendingLocalClearEchoCountByLayout.set(
      layoutKey,
      (pendingLocalClearEchoCountByLayout.get(layoutKey) ?? 0) + 1,
    );
    const decrementLocalClearEcho = () => {
      const rem = (pendingLocalClearEchoCountByLayout.get(layoutKey) ?? 0) - 1;
      if (rem <= 0) pendingLocalClearEchoCountByLayout.delete(layoutKey);
      else pendingLocalClearEchoCountByLayout.set(layoutKey, rem);
    };
    // Fence Clear All behind pre-clear annotation chains & any previous clear barrier, and expose
    // clearBarrierByLayout so post-clear POSTs and GET refreshes wait until bulk DELETE finishes.
    const inFlight: Promise<void>[] = [];
    const prevBarrier = clearBarrierByLayout.get(layoutKey);
    if (prevBarrier) {
      inFlight.push(prevBarrier);
    }
    for (const [root, promise] of annotationMutationChains.entries()) {
      if (
        annotationChainLayoutKey.get(root) === layoutKey &&
        (annotationChainEpoch.get(root) ?? 0) < nextEpoch
      ) {
        inFlight.push(promise);
      }
    }
    const clearPromise = (async () => {
      if (inFlight.length > 0) {
        await Promise.allSettled(inFlight);
      }
      if (client.isDisposed()) {
        decrementLocalClearEcho();
        return;
      }
      try {
        await client.clearAnnotations(docId, layoutName);
      } catch (err) {
        decrementLocalClearEcho();
        surfaceMarkupApiError(err, docId, layoutName);
      }
    })().finally(() => {
      if (clearBarrierByLayout.get(layoutKey) === clearPromise) {
        clearBarrierByLayout.delete(layoutKey);
      }
    });
    clearBarrierByLayout.set(layoutKey, clearPromise);
  }
}

function handleMarkupUndo(): void {
  if (
    markupSyncInFlight.value ||
    !canPerformMarkupHistoryMutation(markupManager.peekUndo())
  ) {
    return;
  }
  const op = markupManager.undo();
  if (!op) return;
  selectedMarkupId.value = markupManager.getSelectedId();
  markupVersion.value += 1;
  if (op.kind === 'update') {
    const patch: { geometry?: { params: number[] }; style?: MarkupStyle; contentText?: string } =
      {};
    if (op.params !== undefined) patch.geometry = { params: op.params };
    if (op.style !== undefined) patch.style = op.style;
    if (op.contentText !== undefined) patch.contentText = op.contentText;
    persistPatchedAnnotation(op.annotationId, op.baseRev, patch);
  } else if (op.kind === 'delete') {
    persistDeletedAnnotation(op.annotationId);
  } else if (op.kind === 'create') {
    persistCreatedAnnotation(op.item);
  }
}

function handleMarkupRedo(): void {
  if (
    markupSyncInFlight.value ||
    !canPerformMarkupHistoryMutation(markupManager.peekRedo())
  ) {
    return;
  }
  const op = markupManager.redo();
  if (!op) return;
  selectedMarkupId.value = markupManager.getSelectedId();
  markupVersion.value += 1;
  if (op.kind === 'update') {
    const patch: { geometry?: { params: number[] }; style?: MarkupStyle; contentText?: string } =
      {};
    if (op.params !== undefined) patch.geometry = { params: op.params };
    if (op.style !== undefined) patch.style = op.style;
    if (op.contentText !== undefined) patch.contentText = op.contentText;
    persistPatchedAnnotation(op.annotationId, op.baseRev, patch);
  } else if (op.kind === 'delete') {
    persistDeletedAnnotation(op.annotationId);
  } else if (op.kind === 'create') {
    persistCreatedAnnotation(op.item);
  }
}

function dedupeConsecutiveWorldPoints(
  pts: ReadonlyArray<readonly [number, number]>,
  eps: number,
): Array<[number, number]> {
  const out: Array<[number, number]> = [];
  for (const pt of pts) {
    const prev = out[out.length - 1];
    if (!prev || Math.hypot(pt[0] - prev[0], pt[1] - prev[1]) > eps) {
      out.push([pt[0], pt[1]]);
    }
  }
  return out;
}

function commitMultiVertexMarkupDraft(): boolean {
  // Keep click-time pixel dedup in handleMarkupPickAtClick; only drop exact-coincident points here
  // so zooming out before pressing Enter never collapses valid previously-picked vertices.
  const pts = dedupeConsecutiveWorldPoints(markupDraftPointsWcs.value, 1e-9);
  const minPts = markupKind.value === 'polyline' ? 2 : 3;
  if (pts.length < minPts) return false;
  const anchor = markupDraftAnchor.value ?? {
    mode: 'manual_wcs' as const,
    entityHandleHex: '0000000000000000',
    viewportId: 0,
    entityGeomHash32: 0,
    entityBboxWcs: null,
    anchorWcs: [pts[0]![0], pts[0]![1]] as [number, number],
  };
  finalizeNewMarkup(markupKind.value, pts, anchor);
  clearMarkupDraft();
  return true;
}

function handleCreateBookmark(title: string): void {
  if (!canManageBookmarks.value) return;
  const fallbackExtents: [number, number, number, number] = sceneExtents.value
    ? [
        sceneExtents.value[0],
        sceneExtents.value[1],
        sceneExtents.value[2],
        sceneExtents.value[3],
      ]
    : [-100, -100, 100, 100];
  const bboxWcs: [number, number, number, number] =
    viewer && !viewer.isDisposed() ? viewer.getVisibleWorldBbox() : fallbackExtents;
  const localId = `local-bm-${Date.now()}-${localBookmarkSeq++}`;
  const localBm: BookmarkItem = {
    bookmarkId: localId,
    docId: activeDrawing.value?.docId ?? 'local-doc',
    layoutName: activeLayoutName.value,
    title,
    bboxWcs,
    authorName: reviewerName.value,
    createdAtMs: Date.now(),
  };
  bookmarkManager.add(localBm);
  bookmarkVersion.value += 1;

  const docId = activeDrawing.value?.docId;
  if (docId && !client.isDisposed()) {
    const root = getBookmarkChainRoot(localId);
    bookmarkChainRootById.set(localId, root);
    bookmarkChainDocId.set(root, docId);
    enqueueBookmarkMutation(localId, async () => {
      if (client.isDisposed()) return;
      try {
        const saved = await client.createBookmark(docId, {
          layoutName: localBm.layoutName,
          title: localBm.title,
          bboxWcs,
        });
        if (saved && saved.bookmarkId) {
          bookmarkServerIdByLocal.set(localId, saved.bookmarkId);
          bookmarkChainRootById.set(saved.bookmarkId, root);
          if (activeDrawing.value?.docId === docId) {
            bookmarkManager.rebindBookmarkId(localId, saved);
            bookmarkVersion.value += 1;
          }
        }
      } catch (err) {
        surfaceMarkupApiError(err, docId);
      }
    });
  }
}

function handleRenameBookmark(bookmarkId: string, title: string): void {
  if (!canManageBookmarks.value) return;
  if (!bookmarkManager.rename(bookmarkId, title)) return;
  bookmarkVersion.value += 1;
  const docId = activeDrawing.value?.docId;
  if (docId && !client.isDisposed()) {
    const root = getBookmarkChainRoot(bookmarkId);
    bookmarkChainDocId.set(root, docId);
    enqueueBookmarkMutation(bookmarkId, async () => {
      if (client.isDisposed()) return;
      const serverId = resolveBookmarkServerId(bookmarkId);
      if (serverId.startsWith('local-bm-')) return;
      try {
        await client.renameBookmark(docId, serverId, title);
      } catch (err) {
        surfaceMarkupApiError(err, docId);
      }
    });
  }
}

function handleRemoveBookmark(bookmarkId: string): void {
  if (!canManageBookmarks.value) return;
  if (!bookmarkManager.remove(bookmarkId)) return;
  bookmarkVersion.value += 1;
  const docId = activeDrawing.value?.docId;
  if (docId && !client.isDisposed()) {
    const root = getBookmarkChainRoot(bookmarkId);
    bookmarkChainDocId.set(root, docId);
    enqueueBookmarkMutation(bookmarkId, async () => {
      if (client.isDisposed()) return;
      const serverId = resolveBookmarkServerId(bookmarkId);
      if (serverId.startsWith('local-bm-')) return;
      try {
        await client.deleteBookmark(docId, serverId);
      } catch (err) {
        surfaceMarkupApiError(err, docId);
      }
    });
  }
}

async function handleJumpToBookmark(bm: BookmarkItem): Promise<void> {
  if (!viewer || viewer.isDisposed()) return;
  const jumpSeq = ++bookmarkJumpSeq;
  const targetLayoutNorm = bm.layoutName.normalize('NFC').trim();
  const activeLayoutNorm = activeLayoutName.value.normalize('NFC').trim();
  if (targetLayoutNorm && targetLayoutNorm !== activeLayoutNorm) {
    const match = activeDrawing.value?.layouts.find(
      (l) => l.name.normalize('NFC').trim() === targetLayoutNorm,
    );
    if (!match) {
      return;
    }
    await loadLayout(match);
  }
  if (
    jumpSeq !== bookmarkJumpSeq ||
    !viewer ||
    viewer.isDisposed() ||
    (activeDrawing.value && bm.docId !== 'local-doc' && activeDrawing.value.docId !== bm.docId) ||
    (targetLayoutNorm && activeLayoutName.value.normalize('NFC').trim() !== targetLayoutNorm)
  ) {
    return;
  }
  // `viewer.flyToBbox` expects WCS coordinates directly (never subtract camera.originX/Y).
  viewer.flyToBbox(bm.bboxWcs, { durationMs: 220, padding: 0.04 });
  syncCameraSnapshot();
}

function cancelDriftPendingPoll(): void {
  if (driftPollTimer) {
    clearTimeout(driftPollTimer);
    driftPollTimer = null;
  }
}

function scheduleDriftPendingPoll(): void {
  cancelDriftPendingPoll();
  const delayMs = Math.min(2500, 350 * (driftPollAttempts + 1));
  driftPollAttempts += 1;
  driftPollTimer = setTimeout(() => {
    driftPollTimer = null;
    if (componentUnmounted || client.isDisposed()) return;
    void syncMarkupsAndBookmarksForActiveLayout();
  }, delayMs);
}

function flushAfterGripDragEnded(dragAnnotationId: string | null, committed: boolean): void {
  if (dragAnnotationId) {
    const stashed = stashedRemoteDuringDrag.get(dragAnnotationId);
    stashedRemoteDuringDrag.delete(dragAnnotationId);
    if (!committed && stashed) {
      if (
        activeDrawing.value?.docId === stashed.docId &&
        activeLayoutName.value.normalize('NFC').trim() === stashed.layoutName.normalize('NFC').trim()
      ) {
        const cur = markupManager.get(stashed.annotationId);
        const anchorChanged =
          cur &&
          (cur.anchoredRevId !== stashed.anchoredRevId ||
            cur.anchor.entityHandleHex !== stashed.anchor.entityHandleHex ||
            cur.anchor.entityGeomHash32 !== stashed.anchor.entityGeomHash32);
        const merged =
          !stashed.drift && !anchorChanged && cur?.drift
            ? { ...stashed, drift: cur.drift }
            : stashed;
        markupManager.upsert(merged, false);
        markupVersion.value += 1;
        if (anchorChanged) {
          void syncMarkupsAndBookmarksForActiveLayout();
        }
      }
    }
  }
  if (deferredSyncAfterDrag) {
    deferredSyncAfterDrag = false;
    void syncMarkupsAndBookmarksForActiveLayout();
  }
}

function canReanchorAnnotation(_item: AnnotationItem): boolean {
  return canManageAnnotation.value;
}

async function handleFocusAnnotation(item: AnnotationItem): Promise<void> {
  if (!viewer || viewer.isDisposed()) return;
  const seq = ++annotationFocusSeq;
  const startDocId = activeDrawing.value?.docId;
  const startRevId = activeDrawing.value?.revId;
  if (!startDocId) return;

  const targetLayoutNorm = item.layoutName.normalize('NFC').trim();
  const activeLayoutNorm = activeLayoutName.value.normalize('NFC').trim();
  if (targetLayoutNorm && targetLayoutNorm !== activeLayoutNorm) {
    const match = activeDrawing.value?.layouts.find(
      (l) => l.name.normalize('NFC').trim() === targetLayoutNorm,
    );
    if (!match) return;
    await loadLayout(match);
    if (
      seq !== annotationFocusSeq ||
      !viewer ||
      viewer.isDisposed() ||
      activeDrawing.value?.docId !== startDocId ||
      activeDrawing.value?.revId !== startRevId
    ) {
      return;
    }
  }
  measureSelectionCapsuleActive.value = false;
  selectedMarkupId.value = item.annotationId;
  markupManager.select(item.annotationId);
  markupVersion.value += 1;

  const tess = markupManager.tessellate(item);
  const [ax, ay] = item.anchor.anchorWcs;
  const pad = Math.max(10, currentMarkupWorldScale() * 8);
  const baseBbox: [number, number, number, number] =
    tess?.bboxWcs ??
    item.anchor.entityBboxWcs ?? [ax - pad, ay - pad, ax + pad, ay + pad];
  let bbox: [number, number, number, number] = baseBbox;
  if (item.drift?.state === 'moved' && item.drift.currentBboxWcs) {
    const [dx0, dy0, dx1, dy1] = item.drift.currentBboxWcs;
    bbox = [
      Math.min(baseBbox[0], dx0, dx1),
      Math.min(baseBbox[1], dy0, dy1),
      Math.max(baseBbox[2], dx0, dx1),
      Math.max(baseBbox[3], dy0, dy1),
    ];
  }
  await viewer.flyToBbox(bbox, { durationMs: 220, padding: 0.45 });
  if (seq !== annotationFocusSeq || !viewer || viewer.isDisposed()) return;
  syncCameraSnapshot();
}

async function handleAddAnnotationReply(payload: {
  annotationId: string;
  body: string;
  statusTransition?: MarkupStatus | null;
  onSuccess?: () => void;
  onSettled?: () => void;
}): Promise<void> {
  const docId = activeDrawing.value?.docId;
  const layoutName = activeLayoutName.value;
  if (
    !docId ||
    client.isDisposed() ||
    !(canReplyAnnotation.value || canManageAnnotation.value)
  ) {
    payload.onSettled?.();
    return;
  }
  const serverId = resolveAnnotationServerId(payload.annotationId);
  if (serverId.startsWith('local-ann-') || submittingReplyIds.value.includes(serverId)) {
    payload.onSettled?.();
    return;
  }
  const cur = markupManager.get(serverId);
  const baseRev = Math.max(cur?.itemRev ?? 1, annotationLastLocalAckedRev.get(serverId) ?? 1);
  addSubmittingReplyId(serverId);
  try {
    const res = await client.addAnnotationReply(docId, serverId, {
      body: payload.body,
      ...(payload.statusTransition ? { statusTransition: payload.statusTransition } : {}),
      baseRev,
    });
    clearSubmittedReplyDraft(
      [payload.annotationId, serverId, res.annotation.annotationId],
      payload.body,
    );
    payload.onSuccess?.();
    if (payload.statusTransition) {
      const prevAck = annotationLastLocalAckedRev.get(res.annotation.annotationId) ?? 0;
      if (res.annotation.itemRev > prevAck) {
        annotationLastLocalAckedRev.set(res.annotation.annotationId, res.annotation.itemRev);
      }
    }
    if (activeDrawing.value?.docId === docId && activeLayoutName.value === layoutName) {
      const liveCur = markupManager.get(res.annotation.annotationId) ?? cur;
      const merged = liveCur?.drift ? { ...res.annotation, drift: liveCur.drift } : res.annotation;
      markupManager.upsert(merged, false);
      markupVersion.value += 1;
    }
  } catch (err) {
    if (err instanceof AnnotationConflictError) {
      surfaceConflictError(docId, layoutName, serverId, err, {
        kind: 'reply',
        body: payload.body,
        statusTransition: payload.statusTransition ?? null,
        ...(payload.onSuccess ? { onSuccess: payload.onSuccess } : {}),
      });
    } else {
      surfaceMarkupApiError(err, docId, layoutName);
    }
  } finally {
    removeSubmittingReplyId(serverId);
    payload.onSettled?.();
  }
}

async function handleTransitionAnnotationStatus(payload: {
  annotationId: string;
  status: MarkupStatus;
}): Promise<void> {
  const docId = activeDrawing.value?.docId;
  const layoutName = activeLayoutName.value;
  const canTransitionTarget =
    payload.status === 'replied' || payload.status === 'resolved'
      ? canReplyAnnotation.value || canManageAnnotation.value
      : canManageAnnotation.value;
  if (!docId || client.isDisposed() || !canTransitionTarget) return;
  const serverId = resolveAnnotationServerId(payload.annotationId);
  if (serverId.startsWith('local-ann-')) return;
  const cur = markupManager.get(serverId);
  const baseRev = Math.max(cur?.itemRev ?? 1, annotationLastLocalAckedRev.get(serverId) ?? 1);
  try {
    const updated = await client.patchAnnotation(docId, serverId, {
      baseRev,
      patch: { status: payload.status },
    });
    annotationLastLocalAckedRev.set(updated.annotationId, updated.itemRev);
    if (activeDrawing.value?.docId === docId && activeLayoutName.value === layoutName) {
      const liveCur = markupManager.get(updated.annotationId) ?? cur;
      markupManager.upsert(liveCur?.drift ? { ...updated, drift: liveCur.drift } : updated, false);
      markupVersion.value += 1;
    }
  } catch (err) {
    if (err instanceof AnnotationConflictError) {
      surfaceConflictError(docId, layoutName, serverId, err, {
        kind: 'patch',
        patch: { status: payload.status },
      });
    } else {
      surfaceMarkupApiError(err, docId, layoutName);
    }
  }
}

async function handleReanchorSingle(
  annotationId: string,
  pinnedScope?: { docId: string; layoutName: string; targetRevId: string },
): Promise<boolean> {
  const docId = pinnedScope?.docId ?? activeDrawing.value?.docId;
  const layoutName = pinnedScope?.layoutName ?? activeLayoutName.value;
  const targetRevId = pinnedScope?.targetRevId ?? activeDrawing.value?.revId;
  if (!docId || !targetRevId || client.isDisposed() || !canManageAnnotation.value) return false;
  const serverId = resolveAnnotationServerId(annotationId);
  if (serverId.startsWith('local-ann-')) return false;
  const cur = markupManager.get(serverId);
  if (cur && !canReanchorAnnotation(cur)) return false;
  const baseRev = Math.max(cur?.itemRev ?? 1, annotationLastLocalAckedRev.get(serverId) ?? 1);
  try {
    const res = await client.reanchorAnnotation(docId, serverId, {
      targetRevId,
      baseRev,
    });
    if (
      activeDrawing.value?.docId !== docId ||
      activeLayoutName.value !== layoutName ||
      activeDrawing.value?.revId !== targetRevId
    ) {
      return false;
    }
    if ('driftPending' in res && res.driftPending) {
      scheduleDriftPendingPoll();
      return true;
    }
    if ('annotationId' in res) {
      annotationLastLocalAckedRev.set(res.annotationId, res.itemRev);
      markupManager.upsert(
        {
          ...res,
          drift: {
            state: 'intact',
            targetRevId,
            driftPending: false,
          },
        },
        false,
      );
      markupVersion.value += 1;
      void syncMarkupsAndBookmarksForActiveLayout();
      return true;
    }
    return false;
  } catch (err) {
    if (err instanceof AnnotationConflictError) {
      surfaceConflictError(docId, layoutName, serverId, err, null);
    } else {
      surfaceMarkupApiError(err, docId, layoutName);
    }
    return false;
  }
}

async function handleReanchorBatchMoved(): Promise<void> {
  const pinnedDocId = activeDrawing.value?.docId;
  const pinnedLayoutName = activeLayoutName.value;
  const pinnedRevId = activeDrawing.value?.revId;
  if (!pinnedDocId || !pinnedRevId) return;
  const moved = activeMarkupItems.value.filter(
    (a) =>
      a.drift?.state === 'moved' &&
      !a.drift.driftPending &&
      canReanchorAnnotation(a),
  );
  for (const item of moved) {
    if (
      activeDrawing.value?.docId !== pinnedDocId ||
      activeLayoutName.value !== pinnedLayoutName ||
      activeDrawing.value?.revId !== pinnedRevId
    ) {
      break;
    }
    await handleReanchorSingle(item.annotationId, {
      docId: pinnedDocId,
      layoutName: pinnedLayoutName,
      targetRevId: pinnedRevId,
    });
  }
}

async function syncMarkupsAndBookmarksForActiveLayout(): Promise<void> {
  const docId = activeDrawing.value?.docId;
  const layoutName = activeLayoutName.value;
  const targetRevId = activeDrawing.value?.revId ?? undefined;
  if (!docId || client.isDisposed()) return;
  const seq = ++markupSyncSeq;
  markupSyncInFlight.value = true;
  const syncWsBuffer: CollabAnnotationEvent[] = [];
  let needsFollowUpSync = false;
  try {
    const barrier = clearBarrierByLayout.get(makeLayoutEpochKey(docId, layoutName));
    if (barrier) {
      await barrier.catch(() => {});
    }
    if (
      seq !== markupSyncSeq ||
      client.isDisposed() ||
      activeDrawing.value?.docId !== docId ||
      activeLayoutName.value !== layoutName ||
      (activeDrawing.value?.revId ?? undefined) !== targetRevId
    ) {
      return;
    }
    inFlightSyncWsBuffer = syncWsBuffer;
    const [anns, bms] = await Promise.all([
      client.listAnnotations(docId, {
        layoutName,
        ...(targetRevId ? { targetRevId } : {}),
      }),
      client.listBookmarks(docId),
    ]);
    if (
      seq !== markupSyncSeq ||
      activeDrawing.value?.docId !== docId ||
      activeLayoutName.value !== layoutName ||
      (activeDrawing.value?.revId ?? undefined) !== targetRevId
    ) {
      return;
    }
    if (markupManager.getActiveGripDrag()) {
      deferredSyncAfterDrag = true;
      return;
    }
    // If buffer overflowed (>256) or a remote clear raced GET, run one clean follow-up sync instead of blind clear replay.
    if (syncWsBuffer.length > 256 || syncWsBuffer.some((e) => e.type === 'annotation.cleared')) {
      needsFollowUpSync = true;
      return;
    }
    // Replay WS annotation events received while GET was in-flight in arrival order (zero livelock).
    const mergedById = new Map<string, AnnotationItem>();
    for (const a of anns) {
      if (locallyDeletedAnnotationIds.has(a.annotationId)) continue;
      mergedById.set(a.annotationId, a);
    }
    const normLayout = layoutName.normalize('NFC').trim();
    let needsTargetRevDriftPoll = false;
    for (const ev of syncWsBuffer) {
      if (
        ev.type === 'annotation.created' ||
        ev.type === 'annotation.updated' ||
        ev.type === 'annotation.replied'
      ) {
        const ann = ev.annotation;
        if (locallyDeletedAnnotationIds.has(ann.annotationId)) continue;
        if (ann.docId !== docId || ann.layoutName.normalize('NFC').trim() !== normLayout) continue;
        const prev = mergedById.get(ann.annotationId);
        if (prev && ann.itemRev < prev.itemRev) continue;
        const anchorChanged =
          prev &&
          (prev.anchoredRevId !== ann.anchoredRevId ||
            prev.anchor.entityHandleHex !== ann.anchor.entityHandleHex ||
            prev.anchor.entityGeomHash32 !== ann.anchor.entityGeomHash32);
        const mergedReplies =
          prev && ann.itemRev === prev.itemRev
            ? mergeAnnotationReplies(prev.replies, ann.replies)
            : ann.replies;
        const nextAnn: AnnotationItem = {
          ...(!ann.drift && !anchorChanged && prev?.drift ? { ...ann, drift: prev.drift } : ann),
          ...(mergedReplies ? { replies: mergedReplies } : {}),
        };
        mergedById.set(ann.annotationId, nextAnn);
        if (
          ev.type === 'annotation.created' &&
          ann.anchor.mode === 'entity' &&
          targetRevId &&
          ann.anchoredRevId !== targetRevId &&
          !nextAnn.drift
        ) {
          needsTargetRevDriftPoll = true;
        }
      } else if (ev.type === 'annotation.deleted') {
        if (ev.layoutName && ev.layoutName.normalize('NFC').trim() !== normLayout) continue;
        mergedById.delete(ev.annotationId);
      }
    }
    // Preserve newer locally-acknowledged HTTP PATCHes that completed while GET was in flight.
    for (const [id, mergedAnn] of Array.from(mergedById.entries())) {
      const curLocal = markupManager.get(id);
      if (
        curLocal &&
        curLocal.itemRev > mergedAnn.itemRev &&
        (annotationLastLocalAckedRev.get(id) ?? 0) >= curLocal.itemRev
      ) {
        mergedById.set(id, {
          ...curLocal,
          replies: mergeAnnotationReplies(curLocal.replies, mergedAnn.replies),
        });
      }
    }
    const mergedAnns = Array.from(mergedById.values());
    const serverAnnIds = new Set(mergedAnns.map((a) => a.annotationId));
    for (const a of mergedAnns) {
      const prevAck = annotationLastLocalAckedRev.get(a.annotationId) ?? 0;
      if (a.itemRev > prevAck) {
        annotationLastLocalAckedRev.set(a.annotationId, a.itemRev);
      }
    }
    // Preserve in-flight optimistic local creates for this (docId, layoutName) that are not yet in GET.
    const layoutKey = makeLayoutEpochKey(docId, layoutName);
    const activeEpoch = clearEpochByLayout.get(layoutKey) ?? 0;
    const pendingLocalAnns = markupManager
      .list(layoutName)
      .filter((item) => {
        if (item.docId !== docId || !item.annotationId.startsWith('local-ann-')) return false;
        const mappedServerId = annotationServerIdByLocal.get(item.annotationId);
        if (mappedServerId && serverAnnIds.has(mappedServerId)) return false;
        const root = getAnnotationChainRoot(item.annotationId);
        return (
          annotationChainEpoch.get(root) === activeEpoch &&
          (annotationPendingCount.get(root) ?? 0) > 0
        );
      });
    markupManager.replaceAll([...mergedAnns, ...pendingLocalAnns]);
    selectedMarkupId.value = markupManager.getSelectedId();
    markupVersion.value += 1;

    if (needsTargetRevDriftPoll || mergedAnns.some((a) => Boolean(a.drift?.driftPending))) {
      scheduleDriftPendingPoll();
    } else {
      cancelDriftPendingPoll();
      driftPollAttempts = 0;
    }

    const serverBmIds = new Set(bms.map((b) => b.bookmarkId));
    const pendingLocalBms = bookmarkManager
      .list()
      .filter((item) => {
        if (item.docId !== docId || !item.bookmarkId.startsWith('local-bm-')) return false;
        const mappedServerId = bookmarkServerIdByLocal.get(item.bookmarkId);
        if (mappedServerId && serverBmIds.has(mappedServerId)) return false;
        return bookmarkMutationChains.has(getBookmarkChainRoot(item.bookmarkId));
      });
    bookmarkManager.replaceAll([...bms, ...pendingLocalBms]);
    bookmarkVersion.value += 1;
  } catch {
    // Keep UI usable when offline or client stub omits endpoints.
  } finally {
    if (inFlightSyncWsBuffer === syncWsBuffer) {
      inFlightSyncWsBuffer = null;
    }
    if (seq === markupSyncSeq) {
      markupSyncInFlight.value = false;
    }
    if (needsFollowUpSync && !componentUnmounted && !client.isDisposed()) {
      void syncMarkupsAndBookmarksForActiveLayout();
    }
  }
}

function findSheetLabel(sceneKey: string): string {
  return availableCompareSheets.value.find((s) => s.sceneKey === sceneKey)?.label ?? sceneKey;
}

function getActiveRegistrationBaseSceneKey(): string {
  if (compareMode.value === 'overlay' && overlaySheets.value.length > 0) {
    return overlaySheets.value[0]!.sceneKey;
  }
  return diffBaseSceneKey.value || activeSceneKey.value || '';
}

function getActiveRegistrationTargetAlignment(): SheetAlignmentTransform {
  const reg = registrationWizard.value;
  if (!reg) return createIdentityAlignment();
  if (compareMode.value === 'overlay') {
    const entry = overlaySheets.value.find((s) => s.sceneKey === reg.targetSceneKey);
    if (entry) return entry.alignment;
  }
  if (diffTargetSceneKey.value === reg.targetSceneKey) {
    return diffAlignment.value;
  }
  return createIdentityAlignment();
}

function redrawRegistrationOverlay(): void {
  const overlay = registrationOverlayCanvasRef.value;
  if (!overlay || !viewer || viewer.isDisposed()) return;
  drawRegistrationAnchors(
    overlay,
    viewer.getCamera(),
    registrationWizard.value,
    getActiveRegistrationTargetAlignment(),
  );
}

async function ensureSceneLoadedForCompare(sceneKey: string): Promise<boolean> {
  if (!sceneKey || !viewer || viewer.isDisposed()) return false;
  if (loadedSceneKeys.has(sceneKey)) return true;

  const candidateDocs: DrawingDetailDto[] = [];
  for (const doc of drawings.value) {
    if (closedDocIds.has(doc.docId)) continue;
    candidateDocs.push(doc);
    const revMap = revisionsByDocId.get(doc.docId);
    if (revMap) {
      for (const revDoc of revMap.values()) {
        if (revDoc !== doc) {
          candidateDocs.push(revDoc);
        }
      }
    }
  }

  for (const doc of candidateDocs) {
    if (closedDocIds.has(doc.docId)) continue;
    for (const lay of doc.layouts) {
      if (makeSceneKey(doc.docId, lay.layoutId) !== sceneKey) continue;
      const xcfBuffer = await client.fetchLayoutXcf(lay.xcfUrl);
      if (!viewer || viewer.isDisposed() || closedDocIds.has(doc.docId)) return false;
      const summary = await viewer.loadSceneBuffer(sceneKey, xcfBuffer, {
        docId: doc.docId,
        ...(doc.revId ? { revId: doc.revId } : {}),
        layoutId: lay.layoutId,
        ...(lay.encoderVersion !== undefined ? { encoderVersion: lay.encoderVersion } : {}),
        ...(lay.etag ? { etag: lay.etag } : {}),
        ...(lay.layoutGeneration !== undefined ? { layoutGeneration: lay.layoutGeneration } : {}),
        ...(doc.rasterBindings ? { rasterBindings: doc.rasterBindings } : {}),
        client,
        activate: false,
      });
      if (!viewer || viewer.isDisposed() || closedDocIds.has(doc.docId)) {
        if (viewer && !viewer.isDisposed()) {
          viewer.closeScene(sceneKey);
        }
        return false;
      }
      loadedSceneKeys.add(sceneKey);
      sceneExtentsByKey.set(sceneKey, normalizeExtentsFromSummary(summary));
      syncLayoutPrimCount(doc.docId, lay.layoutId, summary);
      return true;
    }
  }
  return false;
}

function syncCompareOverlayState(st: CompareOverlayState): void {
  compareMode.value = st.mode;
  diffHotspots.value = st.hotspots;
  if (st.hotspots.length === 0) {
    activeHotspotIndex.value = -1;
  } else if (activeHotspotIndex.value < 0 || activeHotspotIndex.value >= st.hotspots.length) {
    activeHotspotIndex.value = 0;
  }
  compareTilesSyncing.value = st.tilesSyncing;
  compareVramWarning.value = st.vramAssessment?.warning ?? null;

  if (st.mode === 'none') {
    if (registrationWizard.value?.active) {
      cancelRegistrationWizard();
    }
    if (st.vramAssessment && !st.vramAssessment.canAddSheet) {
      comparePanelOpen.value = false;
    }
  } else if (st.mode === 'diff' && st.diff) {
    if (
      registrationWizard.value?.active &&
      diffBaseSceneKey.value &&
      diffBaseSceneKey.value !== st.diff.baseSceneKey
    ) {
      cancelRegistrationWizard();
    }
    diffBaseSceneKey.value = st.diff.baseSceneKey;
    diffTargetSceneKey.value = st.diff.targetSceneKey;
    diffAlignment.value = {
      scale: st.diff.alignment.scale,
      rotationRad: st.diff.alignment.rotationRad,
      translationWcs: [st.diff.alignment.translationWcs[0], st.diff.alignment.translationWcs[1]],
    };
    diffVisibility.value = { ...st.diff.visibility };
    diffCurtainEnabled.value = st.diff.curtainEnabled;
    diffCurtainX.value = st.diff.curtainX;
  } else if (st.mode === 'overlay' && st.overlay) {
    const prevBaseKey = overlaySheets.value[0]?.sceneKey ?? '';
    const nextBaseKey = st.overlay.sheets[0]?.sceneKey ?? '';
    const prevByKey = new Map(overlaySheets.value.map((e) => [e.sceneKey, e]));
    const basePromoted = Boolean(prevBaseKey && nextBaseKey && prevBaseKey !== nextBaseKey);
    if (basePromoted && registrationWizard.value?.active) {
      cancelRegistrationWizard();
    }
    overlaySheets.value = st.overlay.sheets.map((cfg, idx) => {
      const prev = prevByKey.get(cfg.sceneKey);
      return {
        sceneKey: cfg.sceneKey,
        label: prev?.label ?? findSheetLabel(cfg.sceneKey),
        visible: cfg.visible,
        opacity: cfg.opacity,
        tinted: cfg.tintRgba[3] > 0.01,
        tintIndex: prev?.tintIndex ?? idx % MAX_OVERLAY_SHEETS,
        alignment: {
          scale: cfg.alignment.scale,
          rotationRad: cfg.alignment.rotationRad,
          translationWcs: [cfg.alignment.translationWcs[0], cfg.alignment.translationWcs[1]],
        },
        manualAligned: idx === 0 ? false : Boolean(prev?.manualAligned || basePromoted),
      };
    });
  }
  redrawRegistrationOverlay();
}

async function applyDiffComparePair(
  baseKey: string,
  targetKey: string,
  options: { alignment?: SheetAlignmentTransform; fitUnion?: boolean } = {},
): Promise<void> {
  exitMeasureModeForCompare();
  diffBaseSceneKey.value = baseKey;
  diffTargetSceneKey.value = targetKey;
  if (!baseKey || !targetKey || baseKey === targetKey || !viewer || viewer.isDisposed()) {
    return;
  }
  const reqId = ++compareRequestSeq;
  try {
    const [okA, okB] = await Promise.all([
      ensureSceneLoadedForCompare(baseKey),
      ensureSceneLoadedForCompare(targetKey),
    ]);
    if (!okA || !okB || reqId !== compareRequestSeq || !viewer || viewer.isDisposed()) return;

    const auto = viewer.computeAutoSheetAlignment(baseKey, targetKey);
    const chosenAlign = options.alignment ?? auto.alignment;
    diffRequiresManualRegistration.value = options.alignment
      ? false
      : auto.requiresManualRegistration;

    const diffState = viewer.enterDiffCompare(baseKey, targetKey, {
      alignment: chosenAlign,
      visibility: { ...diffVisibility.value },
      palette: resolveThemeDiffPalette(),
      curtainEnabled: diffCurtainEnabled.value,
      curtainX: diffCurtainX.value,
    });

    if (
      options.fitUnion !== false &&
      diffState.mode === 'diff' &&
      diffState.vramAssessment?.canAddSheet !== false &&
      diffState.diff?.baseSceneKey === baseKey &&
      diffState.diff?.targetSceneKey === targetKey
    ) {
      const extA = sceneExtentsByKey.get(baseKey);
      const extB = sceneExtentsByKey.get(targetKey);
      if (extA && extB) {
        const unionExt = computeUnionExtentsWcs(extA, extB, diffState.diff.alignment);
        await viewer.flyToBbox(unionExt, { durationMs: 0, padding: 1.15 });
        syncCameraSnapshot();
      }
    }
  } catch (err) {
    if (reqId === compareRequestSeq) {
      errorMessage.value = err instanceof Error ? err.message : String(err);
    }
  }
}

async function syncMultiOverlayToViewer(fitUnion = false): Promise<void> {
  if (!viewer || viewer.isDisposed()) return;
  exitMeasureModeForCompare();
  const entries = overlaySheets.value.slice(0, MAX_OVERLAY_SHEETS);
  if (entries.length === 0) return;

  const reqId = ++compareRequestSeq;
  try {
    const okFlags = await Promise.all(entries.map((e) => ensureSceneLoadedForCompare(e.sceneKey)));
    if (reqId !== compareRequestSeq || !viewer || viewer.isDisposed()) return;

    const firstOkIdx = okFlags.findIndex(Boolean);
    const baseKey = firstOkIdx >= 0 ? entries[firstOkIdx]!.sceneKey : '';
    const updatedAlignments = new Map<string, SheetAlignmentTransform>();
    const configs: OverlaySheetLayerConfig[] = [];
    for (let i = 0; i < entries.length; i += 1) {
      if (!okFlags[i]) continue;
      const e = entries[i]!;
      let align: SheetAlignmentTransform;
      if (configs.length === 0) {
        align = createIdentityAlignment();
      } else if (!e.manualAligned && baseKey) {
        align = viewer.computeAutoSheetAlignment(baseKey, e.sceneKey).alignment;
        updatedAlignments.set(e.sceneKey, align);
      } else {
        align = e.alignment;
      }
      configs.push({
        sceneKey: e.sceneKey,
        visible: e.visible,
        opacity: e.opacity,
        tintRgba: resolveSheetTintRgba(e.tintIndex, e.tinted),
        alignment: align,
      });
    }
    if (updatedAlignments.size > 0) {
      overlaySheets.value = overlaySheets.value.map((entry) => {
        const autoAlign = updatedAlignments.get(entry.sceneKey);
        return autoAlign
          ? {
              ...entry,
              alignment: {
                scale: autoAlign.scale,
                rotationRad: autoAlign.rotationRad,
                translationWcs: [autoAlign.translationWcs[0], autoAlign.translationWcs[1]],
              },
            }
          : entry;
      });
    }
    if (configs.length === 0) return;
    const overlayState =
      compareMode.value === 'overlay'
        ? viewer.updateMultiOverlay(configs)
        : viewer.enterMultiOverlay(configs);

    const acceptedSheets =
      overlayState.mode === 'overlay' && overlayState.overlay ? overlayState.overlay.sheets : [];
    if (fitUnion && acceptedSheets.length > 0) {
      let unionExt = sceneExtentsByKey.get(acceptedSheets[0]!.sceneKey) ?? null;
      for (let i = 1; i < acceptedSheets.length; i += 1) {
        const ext = sceneExtentsByKey.get(acceptedSheets[i]!.sceneKey);
        if (unionExt && ext) {
          unionExt = computeUnionExtentsWcs(unionExt, ext, acceptedSheets[i]!.alignment);
        } else if (ext) {
          unionExt = ext;
        }
      }
      if (unionExt) {
        await viewer.flyToBbox(unionExt, { durationMs: 0, padding: 1.15 });
        syncCameraSnapshot();
      }
    }
  } catch (err) {
    if (reqId === compareRequestSeq) {
      errorMessage.value = err instanceof Error ? err.message : String(err);
    }
  }
}

function ensureDefaultCompareSelections(): void {
  const sheets = availableCompareSheets.value;
  if (sheets.length === 0) {
    diffBaseSceneKey.value = '';
    diffTargetSceneKey.value = '';
    return;
  }
  const hasKey = (k: string) => sheets.some((s) => s.sceneKey === k);
  const currentActive =
    activeSceneKey.value && hasKey(activeSceneKey.value)
      ? activeSceneKey.value
      : sheets[0]!.sceneKey;

  if (!hasKey(diffTargetSceneKey.value)) {
    diffTargetSceneKey.value = currentActive;
  }
  if (!hasKey(diffBaseSceneKey.value) || diffBaseSceneKey.value === diffTargetSceneKey.value) {
    const other = sheets.find((s) => s.sceneKey !== diffTargetSceneKey.value);
    diffBaseSceneKey.value = other ? other.sceneKey : currentActive;
  }
}

function seedDefaultOverlaySheets(): void {
  const sheets = availableCompareSheets.value;
  if (sheets.length === 0) {
    overlaySheets.value = [];
    return;
  }
  const existingValid = overlaySheets.value.filter((entry) =>
    sheets.some((s) => s.sceneKey === entry.sceneKey),
  );
  if (existingValid.length > 0) {
    overlaySheets.value = existingValid;
    return;
  }
  // Prefer base + target (up to 2) when transitioning from Diff or initial open
  const initialKeys: string[] = [];
  if (diffBaseSceneKey.value && sheets.some((s) => s.sceneKey === diffBaseSceneKey.value)) {
    initialKeys.push(diffBaseSceneKey.value);
  }
  if (
    diffTargetSceneKey.value &&
    diffTargetSceneKey.value !== diffBaseSceneKey.value &&
    sheets.some((s) => s.sceneKey === diffTargetSceneKey.value)
  ) {
    initialKeys.push(diffTargetSceneKey.value);
  }
  for (const s of sheets) {
    if (initialKeys.length >= 2) break;
    if (!initialKeys.includes(s.sceneKey)) initialKeys.push(s.sceneKey);
  }
  const carryManualDiff =
    manualDiffPairKey !== null &&
    manualDiffPairKey === `${diffBaseSceneKey.value}=>${diffTargetSceneKey.value}`;
  overlaySheets.value = initialKeys.map((key, idx) => ({
    sceneKey: key,
    label: findSheetLabel(key),
    visible: true,
    opacity: idx === 0 ? 1 : 0.75,
    tinted: true,
    tintIndex: idx % MAX_OVERLAY_SHEETS,
    alignment:
      idx === 1 && key === diffTargetSceneKey.value
        ? { ...diffAlignment.value, translationWcs: [...diffAlignment.value.translationWcs] }
        : createIdentityAlignment(),
    manualAligned: idx === 1 && key === diffTargetSceneKey.value && carryManualDiff,
  }));
}

function rebaseOverlayEntriesOnBaseRemoved(
  entries: readonly OverlaySheetUiEntry[],
): OverlaySheetUiEntry[] {
  if (entries.length === 0) return [];
  const invNewBase = invertAlignmentTransform(entries[0]!.alignment);
  return entries.map((entry, idx) => {
    if (idx === 0) {
      return { ...entry, alignment: createIdentityAlignment(), manualAligned: false };
    }
    const nextAlign = invNewBase
      ? composeAlignmentWorld(invNewBase, entry.alignment)
      : entry.alignment;
    return {
      ...entry,
      alignment: {
        scale: nextAlign.scale,
        rotationRad: nextAlign.rotationRad,
        translationWcs: [nextAlign.translationWcs[0], nextAlign.translationWcs[1]],
      },
      manualAligned: true,
    };
  });
}

function handleToggleComparePanel(): void {
  const next = !comparePanelOpen.value;
  comparePanelOpen.value = next;
  if (!next) {
    pendingCompareFileOpen = false;
    compareUploadIntentSeq += 1;
    return;
  }

  if (searchPanelOpen.value) {
    closeSearchPanel();
  }
  if (bookmarkPanelOpen.value) {
    closeBookmarkPanel();
  }
  exitMeasureModeForCompare();
  layerPanelOpen.value = false;
  measureLedgerOpen.value = false;
  markupListOpen.value = false;
  activeView.value = 'workbench';
  ensureDefaultCompareSelections();

  if (compareMode.value === 'none') {
    if (compareActiveTab.value === 'diff') {
      if (
        diffBaseSceneKey.value &&
        diffTargetSceneKey.value &&
        diffBaseSceneKey.value !== diffTargetSceneKey.value
      ) {
        const pairKey = `${diffBaseSceneKey.value}=>${diffTargetSceneKey.value}`;
        void applyDiffComparePair(diffBaseSceneKey.value, diffTargetSceneKey.value, {
          ...(manualDiffPairKey === pairKey ? { alignment: diffAlignment.value } : {}),
          fitUnion: true,
        });
      }
    } else {
      seedDefaultOverlaySheets();
      if (overlaySheets.value.length > 0) {
        void syncMultiOverlayToViewer(true);
      }
    }
  }
}

function handleSwitchCompareTab(tab: 'diff' | 'overlay'): void {
  if (registrationWizard.value?.active) {
    cancelRegistrationWizard();
  }
  compareActiveTab.value = tab;
  if (tab === 'diff') {
    ensureDefaultCompareSelections();
    if (
      diffBaseSceneKey.value &&
      diffTargetSceneKey.value &&
      diffBaseSceneKey.value !== diffTargetSceneKey.value
    ) {
      const pairKey = `${diffBaseSceneKey.value}=>${diffTargetSceneKey.value}`;
      void applyDiffComparePair(diffBaseSceneKey.value, diffTargetSceneKey.value, {
        ...(manualDiffPairKey === pairKey ? { alignment: diffAlignment.value } : {}),
        fitUnion: true,
      });
    }
  } else {
    seedDefaultOverlaySheets();
    if (overlaySheets.value.length > 0) {
      void syncMultiOverlayToViewer(true);
    }
  }
}

function handleSelectDiffBase(sceneKey: string): void {
  const prevBase = diffBaseSceneKey.value;
  diffBaseSceneKey.value = sceneKey;
  if (sceneKey && sceneKey === diffTargetSceneKey.value && prevBase && prevBase !== sceneKey) {
    diffTargetSceneKey.value = prevBase;
  }
  manualDiffPairKey = null;
  if (sceneKey && diffTargetSceneKey.value && sceneKey !== diffTargetSceneKey.value) {
    void applyDiffComparePair(sceneKey, diffTargetSceneKey.value, { fitUnion: true });
  }
}

function handleSelectDiffTarget(sceneKey: string): void {
  const prevTarget = diffTargetSceneKey.value;
  diffTargetSceneKey.value = sceneKey;
  if (sceneKey && sceneKey === diffBaseSceneKey.value && prevTarget && prevTarget !== sceneKey) {
    diffBaseSceneKey.value = prevTarget;
  }
  manualDiffPairKey = null;
  if (diffBaseSceneKey.value && sceneKey && diffBaseSceneKey.value !== sceneKey) {
    void applyDiffComparePair(diffBaseSceneKey.value, sceneKey, { fitUnion: true });
  }
}

function handleOpenCompareFile(): void {
  triggerFileDialog(true);
}

function handleUpdateDiffVisibility(next: DiffVisibilityToggles): void {
  diffVisibility.value = { ...next };
  if (viewer && !viewer.isDisposed() && compareMode.value === 'diff') {
    viewer.updateDiffCompare({ visibility: { ...next } });
  }
}

function handleToggleDiffVisChannel(channel: keyof DiffVisibilityToggles): void {
  handleUpdateDiffVisibility({
    ...diffVisibility.value,
    [channel]: !diffVisibility.value[channel],
  });
}

function handleUpdateDiffCurtainEnabled(enabled: boolean): void {
  diffCurtainEnabled.value = enabled;
  if (viewer && !viewer.isDisposed() && compareMode.value === 'diff') {
    viewer.updateDiffCompare({ curtainEnabled: enabled, curtainX: diffCurtainX.value });
  }
}

function handleUpdateDiffCurtainX(nextX: number): void {
  const clamped = Math.min(1, Math.max(0, nextX));
  diffCurtainX.value = clamped;
  if (viewer && !viewer.isDisposed() && compareMode.value === 'diff') {
    viewer.updateDiffCompare({ curtainX: clamped });
  }
}

function handleRefreshDiffHotspots(): void {
  if (viewer && !viewer.isDisposed() && compareMode.value === 'diff') {
    viewer.refreshDiffHotspots();
  }
}

async function handleStepDiffHotspot(delta: -1 | 1): Promise<void> {
  const total = diffHotspots.value.length;
  if (total === 0 || !viewer || viewer.isDisposed()) return;
  const nextIdx =
    activeHotspotIndex.value < 0
      ? delta > 0
        ? 0
        : total - 1
      : (activeHotspotIndex.value + delta + total) % total;
  activeHotspotIndex.value = nextIdx;
  await viewer.flyToDiffHotspot(nextIdx);
  syncCameraSnapshot();
}

function handleResetDiffAlignment(): void {
  if (!diffBaseSceneKey.value || !diffTargetSceneKey.value) return;
  manualDiffPairKey = null;
  registrationError.value = null;
  void applyDiffComparePair(diffBaseSceneKey.value, diffTargetSceneKey.value, { fitUnion: true });
}

function handleAddOverlaySheet(sceneKey: string): void {
  if (overlaySheets.value.length >= MAX_OVERLAY_SHEETS) return;
  if (overlaySheets.value.some((s) => s.sceneKey === sceneKey)) return;
  const usedTints = new Set(overlaySheets.value.map((s) => s.tintIndex % MAX_OVERLAY_SHEETS));
  let tintIndex = overlaySheets.value.length % MAX_OVERLAY_SHEETS;
  for (let i = 0; i < MAX_OVERLAY_SHEETS; i += 1) {
    if (!usedTints.has(i)) {
      tintIndex = i;
      break;
    }
  }
  const baseKey = overlaySheets.value[0]?.sceneKey ?? '';
  const initialAlign =
    baseKey && viewer && !viewer.isDisposed() && loadedSceneKeys.has(baseKey) && loadedSceneKeys.has(sceneKey)
      ? viewer.computeAutoSheetAlignment(baseKey, sceneKey).alignment
      : createIdentityAlignment();
  overlaySheets.value = [
    ...overlaySheets.value,
    {
      sceneKey,
      label: findSheetLabel(sceneKey),
      visible: true,
      opacity: 0.75,
      tinted: true,
      tintIndex,
      alignment: initialAlign,
      manualAligned: false,
    },
  ];
  void syncMultiOverlayToViewer(false);
}

function handleRemoveOverlaySheet(index: number): void {
  if (index < 0 || index >= overlaySheets.value.length) return;
  const removed = overlaySheets.value[index]!;
  if (
    registrationWizard.value?.active &&
    (registrationWizard.value.targetSceneKey === removed.sceneKey || index === 0)
  ) {
    cancelRegistrationWizard();
  }
  const remaining = overlaySheets.value.filter((_, i) => i !== index);
  overlaySheets.value = index === 0 ? rebaseOverlayEntriesOnBaseRemoved(remaining) : remaining;
  if (overlaySheets.value.length === 0) {
    handleExitCompareOverlay();
  } else {
    void syncMultiOverlayToViewer(index === 0);
  }
}

function handleSetOverlayVisible(index: number, visible: boolean): void {
  overlaySheets.value = overlaySheets.value.map((s, i) =>
    i === index ? { ...s, visible } : s,
  );
  void syncMultiOverlayToViewer(false);
}

function handleSetOverlayOpacity(index: number, opacity: number): void {
  const clamped = Math.min(1, Math.max(0, opacity));
  overlaySheets.value = overlaySheets.value.map((s, i) =>
    i === index ? { ...s, opacity: clamped } : s,
  );
  void syncMultiOverlayToViewer(false);
}

function handleToggleOverlayTint(index: number): void {
  overlaySheets.value = overlaySheets.value.map((s, i) =>
    i === index ? { ...s, tinted: !s.tinted } : s,
  );
  void syncMultiOverlayToViewer(false);
}

function handleExitCompareOverlay(): void {
  compareRequestSeq += 1;
  compareUploadIntentSeq += 1;
  pendingCompareFileOpen = false;
  manualDiffPairKey = null;
  cancelRegistrationWizard();
  registrationError.value = null;
  clearMobileDisplacedIf('compare');
  comparePanelOpen.value = false;
  diffCurtainEnabled.value = false;
  compareMode.value = 'none';
  diffHotspots.value = [];
  activeHotspotIndex.value = -1;
  compareTilesSyncing.value = false;
  compareVramWarning.value = null;
  if (viewer && !viewer.isDisposed()) {
    viewer.exitCompareOverlay();
  }
}

function handleStartRegistration(targetSceneKey: string): void {
  if (!targetSceneKey) return;
  if (searchPanelOpen.value) {
    closeSearchPanel();
  }
  if (bookmarkPanelOpen.value) {
    closeBookmarkPanel();
  }
  exitMarkupMode();
  if (measureActive.value || measureLedgerOpen.value) {
    exitMeasureMode();
  }
  if (activeTool.value === 'zoom-window') {
    activeTool.value = 'pan';
    windowZoomRect.value = null;
    viewer?.setTool('pan');
    blurExitedRailFocus('zoom-window');
  }
  registrationError.value = null;
  registrationWizard.value = {
    active: true,
    targetSceneKey,
    step: 'A1',
    a1Wcs: null,
    a2Wcs: null,
    b1Wcs: null,
    b2Wcs: null,
    error: null,
  };
  redrawRegistrationOverlay();
}

function cancelRegistrationWizard(): void {
  if (!registrationWizard.value) return;
  registrationWizard.value = null;
  activeSnapResult.value = null;
  redrawSnapOverlay();
  redrawRegistrationOverlay();
}

function undoRegistrationStep(): boolean {
  const reg = registrationWizard.value;
  if (!reg || !reg.active) return false;
  registrationError.value = null;
  if (reg.step === 'B2') {
    registrationWizard.value = { ...reg, step: 'B1', b1Wcs: null, b2Wcs: null, error: null };
    redrawRegistrationOverlay();
    return true;
  }
  if (reg.step === 'B1') {
    registrationWizard.value = { ...reg, step: 'A2', a2Wcs: null, b1Wcs: null, error: null };
    redrawRegistrationOverlay();
    return true;
  }
  if (reg.step === 'A2') {
    registrationWizard.value = { ...reg, step: 'A1', a1Wcs: null, a2Wcs: null, error: null };
    redrawRegistrationOverlay();
    return true;
  }
  return false;
}

function handleRegistrationPickAtScreen(offsetX: number, offsetY: number): void {
  const reg = registrationWizard.value;
  if (!reg || !reg.active || !viewer || viewer.isDisposed()) return;

  const cam = viewer.getCamera();
  const rawWorld = cam.screenToWorld(offsetX, offsetY);
  const baseKey = getActiveRegistrationBaseSceneKey();

  if (reg.step === 'A1' || reg.step === 'A2') {
    let pt: [number, number] = [rawWorld.x, rawWorld.y];
    if (snapEnabled.value && baseKey) {
      const hit = viewer.querySnapAtWorld(rawWorld.x, rawWorld.y, {
        sceneKey: baseKey,
        radiusWorld: snapAperturePx.value / Math.max(1e-9, cam.scale),
      });
      if (hit) {
        pt = [hit.x, hit.y];
        activeSnapResult.value = hit;
        redrawSnapOverlay();
      }
    }
    if (reg.step === 'A1') {
      registrationWizard.value = { ...reg, a1Wcs: pt, step: 'A2', error: null };
    } else {
      if (reg.a1Wcs && Math.hypot(pt[0] - reg.a1Wcs[0], pt[1] - reg.a1Wcs[1]) <= 1e-9) {
        const msg = 'A1 与 A2 重合，请拾取基准图上不同的第 2 个特征点';
        registrationError.value = msg;
        registrationWizard.value = { ...reg, a2Wcs: null, error: msg };
        redrawRegistrationOverlay();
        return;
      }
      registrationWizard.value = { ...reg, a2Wcs: pt, step: 'B1', error: null };
    }
    registrationError.value = null;
    redrawRegistrationOverlay();
    return;
  }

  // Step B1 / B2: inverse cross-sheet OSnap directly in Sheet B native WCS
  const targetAlign = getActiveRegistrationTargetAlignment();
  let ptB: [number, number];
  if (snapEnabled.value) {
    const cross = viewer.queryCrossSheetSnapAtWorld(
      rawWorld.x,
      rawWorld.y,
      reg.targetSceneKey,
      targetAlign,
    );
    if (cross) {
      ptB = [cross.targetHit.x, cross.targetHit.y];
      activeSnapResult.value = {
        ...cross.targetHit,
        x: cross.alignedWorldA[0],
        y: cross.alignedWorldA[1],
      };
      redrawSnapOverlay();
    } else {
      const inv = invertAlignmentWorld(targetAlign, [rawWorld.x, rawWorld.y], 0);
      ptB = inv ? inv.worldB : [rawWorld.x, rawWorld.y];
    }
  } else {
    const inv = invertAlignmentWorld(targetAlign, [rawWorld.x, rawWorld.y], 0);
    ptB = inv ? inv.worldB : [rawWorld.x, rawWorld.y];
  }

  if (reg.step === 'B1') {
    registrationWizard.value = { ...reg, b1Wcs: ptB, step: 'B2', error: null };
    registrationError.value = null;
    redrawRegistrationOverlay();
    return;
  }

  // Final B2 commit: solve 2-point similarity transform in WASM f64
  if (!reg.a1Wcs || !reg.a2Wcs || !reg.b1Wcs || !baseKey) {
    cancelRegistrationWizard();
    return;
  }
  const solved = viewer.registerSheetAlignment2Pt(
    baseKey,
    reg.targetSceneKey,
    reg.a1Wcs,
    reg.a2Wcs,
    reg.b1Wcs,
    ptB,
  );
  if (!solved) {
    const msg = '配准点间距过小或退化，请重新拾取对比图第 2 点 (B2)';
    registrationError.value = msg;
    registrationWizard.value = { ...reg, b2Wcs: null, error: msg };
    redrawRegistrationOverlay();
    return;
  }

  diffRequiresManualRegistration.value = false;
  registrationError.value = null;
  if (compareMode.value === 'diff' && diffTargetSceneKey.value === reg.targetSceneKey) {
    manualDiffPairKey = `${baseKey}=>${reg.targetSceneKey}`;
    diffAlignment.value = {
      scale: solved.scale,
      rotationRad: solved.rotationRad,
      translationWcs: [solved.translationWcs[0], solved.translationWcs[1]],
    };
  } else if (compareMode.value === 'overlay') {
    overlaySheets.value = overlaySheets.value.map((s) =>
      s.sceneKey === reg.targetSceneKey
        ? {
            ...s,
            alignment: {
              scale: solved.scale,
              rotationRad: solved.rotationRad,
              translationWcs: [solved.translationWcs[0], solved.translationWcs[1]],
            },
            manualAligned: true,
          }
        : s,
    );
  }
  cancelRegistrationWizard();
}

function getViewportClipPolygonRte(viewportId: number): readonly [number, number][] | null {
  if (!viewer || viewer.isDisposed() || !activeSceneKey.value) return null;
  try {
    return viewer.getViewportClipPolygonRte(viewportId, activeSceneKey.value);
  } catch {
    return null;
  }
}

function handleOpenMeasureCalibration(): void {
  calibrationTargetSpace.value = activeMeasureSpace.value;
  measureCalibrationOpen.value = true;
}

function handleSelectCalibrationSpace(space: MeasureSpaceDescriptor): void {
  calibrationTargetSpace.value = space;
}

function handleApplyCalibrationPreset(presetKey: string): void {
  if (!activeSceneKey.value) return;
  measureStore.setCalibrationPreset(activeSceneKey.value, activeMeasureSpaceKey.value, presetKey);
  measureVersion.value += 1;
}

function handleApplyCalibrationFactor(factor: number): void {
  if (!activeSceneKey.value) return;
  if (!Number.isFinite(factor) || factor <= 0) return;
  const rounded = Math.round(factor);
  const presetLabel =
    Math.abs(factor - 1) < 1e-6
      ? '1:1'
      : factor >= 1 && Math.abs(factor - rounded) < 1e-4
        ? `1:${rounded}`
        : null;
  measureStore.setCalibrationFactor(
    activeSceneKey.value,
    activeMeasureSpaceKey.value,
    factor,
    presetLabel,
  );
  measureVersion.value += 1;
}

function handleResetCalibration(): void {
  if (!activeSceneKey.value) return;
  measureStore.resetCalibration(activeSceneKey.value, activeMeasureSpaceKey.value);
  clearTwoPointPendingState();
  measureVersion.value += 1;
}

function handleStartTwoPointCalibrationPick(source: 'subpanel' | 'dialog' = 'dialog'): void {
  twoPointCalSource.value = source;
  clearMeasureDraft();
  clearTwoPointPendingState();
  clearMeasureNotice();
  measureSelectionCapsuleActive.value = false;
  measureCalibrationOpen.value = false;
  measureActive.value = true;
  twoPointCalActive.value = true;
  twoPointCalPointsWorld.value = [];
  if (source === 'dialog') {
    const chosenSpace = calibrationTargetSpace.value;
    twoPointCalSpace.value = chosenSpace;
    lockedViewportId.value =
      chosenSpace && chosenSpace.kind === 'viewport' ? chosenSpace.viewportId : null;
  } else {
    twoPointCalSpace.value = null;
    lockedViewportId.value = null;
  }
}

function handleCancelTwoPointScalePopover(): void {
  clearTwoPointPendingState();
}

function handleApplyTwoPointCalibration(
  knownRealLength: number,
  knownUnit: MeasureDisplayUnit,
): void {
  const pending = twoPointPending.value;
  if (!activeSceneKey.value || !pending || pending.sessionKey !== activeSceneKey.value) return;
  const targetSpace = pending.space;
  const spaceKey = makeMeasureSpaceKey(targetSpace);
  const srcMm = resolveSpaceSourceMm(
    targetSpace,
    activeMeasureUnitMeta.value,
    measureSourceUnitOverride.value,
  );
  measureStore.calibrateByTwoPointReference(
    activeSceneKey.value,
    spaceKey,
    pending.rawLength,
    knownRealLength,
    knownUnit,
    srcMm,
  );
  calibrationTargetSpace.value = targetSpace;
  clearTwoPointPendingState();
  measureVersion.value += 1;
  measureCalibrationOpen.value = false;
  showMeasureNotice(`已完成 ${formatMeasureSpaceBadge(targetSpace)} 两点参考比例校准`);
}

function handleSetMeasurePrecision(precision: number): void {
  measureStore.setPrecision(precision);
  measureVersion.value += 1;
}

function handleSetMeasureSourceUnitOverride(code: number | null): void {
  if (!activeDocId.value) return;
  measureStore.setSourceUnitOverrideForDoc(activeDocId.value, code);
  measureVersion.value += 1;
}

function handleUpdateCalloutOffset(id: string, offsetPx: [number, number]): void {
  if (!activeSceneKey.value) return;
  measureStore.setCalloutOffset(activeSceneKey.value, id, offsetPx);
  measureVersion.value += 1;
}

function handleSelectMeasurement(id: string | null): void {
  if (
    id !== null &&
    !twoPointCalActive.value &&
    (draftPointsWorld.value.length > 0 || draftFirstLineWorld.value !== null)
  ) {
    clearMeasureDraft();
  }
  selectedMeasureId.value = id;
  if (id === null) {
    measureSelectionCapsuleActive.value = false;
  }
}

function handleSelectMeasureCallout(id: string): void {
  handleSelectMeasurement(id);
  if (twoPointCalActive.value || twoPointPopoverAnchorWorld.value !== null) {
    measureSelectionCapsuleActive.value = false;
    return;
  }
  if (selectedMarkupId.value !== null) {
    selectedMarkupId.value = null;
    markupManager.select(null);
    markupVersion.value += 1;
  }
  measureSelectionCapsuleActive.value = true;
}

async function handleFocusMeasurement(item: EvaluatedMeasurement): Promise<void> {
  handleSelectMeasurement(item.record.id);
  measureSelectionCapsuleActive.value = false;
  if (viewer && !viewer.isDisposed()) {
    const bbox = computeMeasurementFocusRteBbox(item.record);
    await viewer.flyToRteBbox(bbox, { durationMs: 200, padding: 2.2 });
    syncCameraSnapshot();
  }
}

function handleCopyMeasurement(_item: EvaluatedMeasurement): void {
  // Single clipboard write is executed & confirmed inside MeasureLedgerPanel.vue.
}

function handleRemoveMeasurement(id: string): void {
  if (!activeSceneKey.value) return;
  measureStore.removeItem(activeSceneKey.value, id);
  if (selectedMeasureId.value === id) {
    selectedMeasureId.value = null;
    measureSelectionCapsuleActive.value = false;
  }
  measureVersion.value += 1;
}

function handleClearMeasurements(): void {
  if (!activeSceneKey.value) return;
  measureStore.clearSession(activeSceneKey.value);
  selectedMeasureId.value = null;
  measureSelectionCapsuleActive.value = false;
  measureVersion.value += 1;
}

function commitMultiVertexMeasureDraft(): boolean {
  if (!viewer || viewer.isDisposed() || !activeSceneKey.value) return false;
  if (measureMode.value === 'polyline' && draftPointsWorld.value.length >= 2) {
    const rec = viewer.measurePolylineWorld(draftPointsWorld.value, draftSpace.value ?? undefined);
    addCommittedMeasurement(rec);
    clearMeasureDraft();
    return true;
  }
  if (
    measureMode.value === 'area' &&
    draftPointsWorld.value.length >= 3
  ) {
    const rec = viewer.measurePolygonAreaWorld(draftPointsWorld.value, draftSpace.value ?? undefined);
    if (rec) {
      addCommittedMeasurement(rec);
      clearMeasureDraft();
      return true;
    }
    showMeasureNotice('无法计算当前多边形面积，请检查顶点是否有效');
  }
  return false;
}

function undoMeasureDraftVertex(): boolean {
  if (twoPointCalActive.value && twoPointCalPointsWorld.value.length > 0) {
    twoPointCalPointsWorld.value = twoPointCalPointsWorld.value.slice(0, -1);
    if (twoPointCalPointsWorld.value.length === 0) {
      twoPointCalSpace.value = null;
      lockedViewportId.value = null;
      setSnapBase(null);
    }
    redrawSnapOverlay();
    return true;
  }
  if (draftPointsWorld.value.length > 0) {
    draftPointsWorld.value = draftPointsWorld.value.slice(0, -1);
    if (draftPointsWorld.value.length === 0) {
      draftSpace.value = null;
      lockedViewportId.value = null;
      setSnapBase(null);
    } else {
      setSnapBase(
        draftPointsWorld.value[draftPointsWorld.value.length - 1] ?? null,
        draftSpace.value,
      );
    }
    refreshActiveSnap();
    redrawSnapOverlay();
    return true;
  }
  if (draftFirstLineWorld.value) {
    draftFirstLineWorld.value = null;
    draftFirstLinePickWorld.value = null;
    draftSpace.value = null;
    lockedViewportId.value = null;
    return true;
  }
  return false;
}

function computeTwoLineSectorCursorWorld(
  lineA: readonly [WorldCoords, WorldCoords],
  lineB: readonly [WorldCoords, WorldCoords],
  pickA: WorldCoords,
  pickB: WorldCoords,
): WorldCoords {
  const dax = lineA[1].x - lineA[0].x;
  const day = lineA[1].y - lineA[0].y;
  const dbx = lineB[1].x - lineB[0].x;
  const dby = lineB[1].y - lineB[0].y;
  const la = Math.hypot(dax, day);
  const lb = Math.hypot(dbx, dby);
  const cr = dax * dby - day * dbx;
  if (la <= 1e-12 || lb <= 1e-12 || Math.abs(cr) <= 1e-9 * la * lb) {
    return pickB;
  }
  const t = ((lineB[0].x - lineA[0].x) * dby - (lineB[0].y - lineA[0].y) * dbx) / cr;
  const vx = lineA[0].x + t * dax;
  const vy = lineA[0].y + t * day;
  const dot1 = (pickA.x - vx) * dax + (pickA.y - vy) * day;
  const dot2 = (pickB.x - vx) * dbx + (pickB.y - vy) * dby;
  const s1 = dot1 >= 0 ? 1 : -1;
  const s2 = dot2 >= 0 ? 1 : -1;
  const u1x = (s1 * dax) / la;
  const u1y = (s1 * day) / la;
  const u2x = (s2 * dbx) / lb;
  const u2y = (s2 * dby) / lb;
  const bx = u1x + u2x;
  const by = u1y + u2y;
  const bl = Math.hypot(bx, by);
  if (bl <= 1e-9) {
    return pickB;
  }
  const step = Math.max(1e-3, Math.min(la, lb) * 0.5);
  return { x: vx + (bx / bl) * step, y: vy + (by / bl) * step };
}

function resolveUnlockedSpaceAtWorld(
  rawWorld: WorldCoords,
  pt: WorldCoords,
  snappedVptId: number | null,
): MeasureSpaceDescriptor {
  if (!viewer || viewer.isDisposed()) return defaultLayoutMeasureSpace.value;
  let pickedVpId = snappedVptId;
  if (pickedVpId === null && isActivePaperLayout.value) {
    const primPick = viewer.queryPickPrimitiveAtWorld(rawWorld.x, rawWorld.y);
    if (primPick) {
      if (primPick.viewportId === 0) {
        pickedVpId = 0;
      } else if (viewer.isPointInLockedViewportAtWorld(pt.x, pt.y, primPick.viewportId)) {
        pickedVpId = primPick.viewportId;
      }
    }
  }
  return viewer.resolveMeasureSpaceAtWorld(pt.x, pt.y, pickedVpId);
}

function handleMeasurePickAtScreen(offsetX: number, offsetY: number, isDoubleClickTail = false): void {
  if (!viewer || viewer.isDisposed() || !activeSceneKey.value) return;
  measureSelectionCapsuleActive.value = false;
  const cam = viewer.getCamera();
  const rawWorld = cam.screenToWorld(offsetX, offsetY);

  // Synchronously refresh OSnap at click time so touch taps or clicks right after `F`/zoom never use stale snap hits.
  let freshSnap: SnapQueryResult | null = null;
  if (snapEnabled.value) {
    freshSnap = viewer.querySnapAtWorld(
      rawWorld.x,
      rawWorld.y,
      snapBasePoint.value || lockedViewportId.value !== null
        ? {
            ...(snapBasePoint.value ? { basePointWorld: snapBasePoint.value } : {}),
            ...(lockedViewportId.value !== null
              ? { lockedViewportId: lockedViewportId.value }
              : {}),
          }
        : undefined,
    );
    activeSnapResult.value = freshSnap;
    redrawSnapOverlay();
  }
  const snappedWorld: WorldCoords = freshSnap ? { x: freshSnap.x, y: freshSnap.y } : rawWorld;
  const snappedVptId = freshSnap ? freshSnap.viewportId : null;

  const resolveFirstPickSpace = (pt: WorldCoords): MeasureSpaceDescriptor =>
    resolveUnlockedSpaceAtWorld(rawWorld, pt, snappedVptId);

  const verifyLockedViewport = (pt: WorldCoords): boolean => {
    if (lockedViewportId.value === null) return true;
    const inside = viewer!.isPointInLockedViewportAtWorld(pt.x, pt.y, lockedViewportId.value);
    if (!inside) {
      showMeasureNotice('已锁定当前视口，请在视口边界内继续拾取（Esc 取消）');
      return false;
    }
    return true;
  };

  // 1. Interactive 2-Point Reference Calibration Pick Mode
  if (twoPointCalActive.value) {
    if (twoPointCalPointsWorld.value.length === 0) {
      if (twoPointCalSpace.value) {
        if (!verifyLockedViewport(snappedWorld)) return;
      } else {
        const sp = resolveFirstPickSpace(snappedWorld);
        twoPointCalSpace.value = sp;
        lockedViewportId.value = sp.kind === 'viewport' ? sp.viewportId : null;
      }
      twoPointCalPointsWorld.value = [snappedWorld];
      setSnapBase(snappedWorld, twoPointCalSpace.value);
      refreshActiveSnap();
      return;
    }
    if (!verifyLockedViewport(snappedWorld)) return;
    const p0 = twoPointCalPointsWorld.value[0]!;
    const sp = twoPointCalSpace.value ?? viewer.resolveMeasureSpaceAtWorld(p0.x, p0.y, null);
    const measured = viewer.measureLengthBetweenWorld(p0, snappedWorld, sp);
    if (measured.rawLength <= 1e-9) {
      showMeasureNotice('两点重合，请拾取不同的参考端点');
      return;
    }
    twoPointPending.value = {
      referenceId: nextTwoPointReferenceId++,
      sessionKey: activeSceneKey.value,
      space: sp,
      rawLength: measured.rawLength,
    };
    calibrationTargetSpace.value = sp;
    clearTwoPointCalState();
    if (twoPointCalSource.value === 'subpanel') {
      twoPointPopoverAnchorWorld.value = snappedWorld;
    } else {
      measureCalibrationOpen.value = true;
    }
    return;
  }

  // 2. Normal M-01..M-06 Measurement Tools
  switch (measureMode.value) {
    case 'length': {
      if (draftPointsWorld.value.length === 0) {
        const sp = resolveFirstPickSpace(snappedWorld);
        draftSpace.value = sp;
        lockedViewportId.value = sp.kind === 'viewport' ? sp.viewportId : null;
        draftPointsWorld.value = [snappedWorld];
        setSnapBase(snappedWorld, draftSpace.value);
        refreshActiveSnap();
        return;
      }
      if (!verifyLockedViewport(snappedWorld)) return;
      const p0 = draftPointsWorld.value[0]!;
      const rec = viewer.measureLengthBetweenWorld(p0, snappedWorld, draftSpace.value ?? undefined);
      addCommittedMeasurement(rec);
      clearMeasureDraft();
      return;
    }

    case 'polyline': {
      if (isDoubleClickTail) return;
      if (draftPointsWorld.value.length === 0) {
        const sp = resolveFirstPickSpace(snappedWorld);
        draftSpace.value = sp;
        lockedViewportId.value = sp.kind === 'viewport' ? sp.viewportId : null;
        draftPointsWorld.value = [snappedWorld];
        setSnapBase(snappedWorld, draftSpace.value);
        refreshActiveSnap();
        return;
      }
      if (!verifyLockedViewport(snappedWorld)) return;
      const prev = draftPointsWorld.value[draftPointsWorld.value.length - 1]!;
      if (Math.hypot(snappedWorld.x - prev.x, snappedWorld.y - prev.y) < 1e-6) return;
      draftPointsWorld.value = [...draftPointsWorld.value, snappedWorld];
      setSnapBase(snappedWorld, draftSpace.value);
      refreshActiveSnap();
      return;
    }

    case 'area': {
      if (isDoubleClickTail) return;
      if (draftPointsWorld.value.length === 0) {
        const sp = resolveFirstPickSpace(snappedWorld);
        draftSpace.value = sp;
        lockedViewportId.value = sp.kind === 'viewport' ? sp.viewportId : null;
        draftPointsWorld.value = [snappedWorld];
        setSnapBase(snappedWorld, draftSpace.value);
        refreshActiveSnap();
        return;
      }
      if (!verifyLockedViewport(snappedWorld)) return;
      // Clicking back near the first vertex when >= 3 vertices closes the polygon
      if (draftPointsWorld.value.length >= 3) {
        const first = draftPointsWorld.value[0]!;
        const [fSx, fSy] = cam.worldToScreen(first.x, first.y);
        const [cSx, cSy] = cam.worldToScreen(snappedWorld.x, snappedWorld.y);
        if (Math.hypot(cSx - fSx, cSy - fSy) <= 8) {
          commitMultiVertexMeasureDraft();
          return;
        }
      }
      const prev = draftPointsWorld.value[draftPointsWorld.value.length - 1]!;
      if (Math.hypot(snappedWorld.x - prev.x, snappedWorld.y - prev.y) < 1e-6) return;
      if (draftPointsWorld.value.length >= 256) {
        showMeasureNotice('手动多边形最多支持 256 个顶点，按 Enter 完成测量');
        return;
      }
      draftPointsWorld.value = [...draftPointsWorld.value, snappedWorld];
      setSnapBase(snappedWorld, draftSpace.value);
      refreshActiveSnap();
      return;
    }

    case 'angle': {
      if (measureAngleMode.value === 'two-line') {
        const pick = viewer.queryPickPrimitiveAtWorld(rawWorld.x, rawWorld.y, {
          ...(lockedViewportId.value !== null ? { lockedViewportId: lockedViewportId.value } : {}),
        });
        if (!pick || pick.kind !== 'segment') {
          showMeasureNotice('请点击直线段图元（或切换三点角度模式）');
          return;
        }
        const ox = cam.originX;
        const oy = cam.originY;
        const segWorld: [WorldCoords, WorldCoords] = [
          { x: pick.p0Rte[0] + ox, y: pick.p0Rte[1] + oy },
          { x: pick.p1Rte[0] + ox, y: pick.p1Rte[1] + oy },
        ];
        if (!draftFirstLineWorld.value) {
          const sp = viewer.resolveMeasureSpaceAtWorld(rawWorld.x, rawWorld.y, pick.viewportId);
          draftSpace.value = sp;
          lockedViewportId.value = sp.kind === 'viewport' ? sp.viewportId : null;
          draftFirstLineWorld.value = segWorld;
          draftFirstLinePickWorld.value = rawWorld;
          clearMeasureNotice();
          return;
        }
        const sectorWorld = draftFirstLinePickWorld.value
          ? computeTwoLineSectorCursorWorld(
              draftFirstLineWorld.value,
              segWorld,
              draftFirstLinePickWorld.value,
              rawWorld,
            )
          : rawWorld;
        const rec = viewer.measureAngleFromLinesWorld(
          draftFirstLineWorld.value,
          segWorld,
          sectorWorld,
          draftSpace.value ?? undefined,
        );
        addCommittedMeasurement(rec);
        clearMeasureDraft();
        clearMeasureNotice();
        return;
      }

      // Three-point angle mode: V -> A -> B
      if (draftPointsWorld.value.length === 0) {
        const sp = resolveFirstPickSpace(snappedWorld);
        draftSpace.value = sp;
        lockedViewportId.value = sp.kind === 'viewport' ? sp.viewportId : null;
        draftPointsWorld.value = [snappedWorld];
        setSnapBase(snappedWorld, draftSpace.value);
        refreshActiveSnap();
        return;
      }
      if (!verifyLockedViewport(snappedWorld)) return;
      if (draftPointsWorld.value.length === 1) {
        draftPointsWorld.value = [...draftPointsWorld.value, snappedWorld];
        return;
      }
      const v = draftPointsWorld.value[0]!;
      const a = draftPointsWorld.value[1]!;
      const rec = viewer.measureAngleFromPointsWorld(
        v,
        a,
        snappedWorld,
        draftSpace.value ?? undefined,
      );
      addCommittedMeasurement(rec);
      clearMeasureDraft();
      return;
    }

    case 'coordinate': {
      const sp = resolveFirstPickSpace(snappedWorld);
      const rec = viewer.measureCoordinateAtWorld(snappedWorld.x, snappedWorld.y, sp);
      addCommittedMeasurement(rec);
      return;
    }

    case 'arc': {
      if (draftPointsWorld.value.length === 0) {
        const analyticRec = viewer.pickAndMeasureArcAtWorld(rawWorld.x, rawWorld.y);
        if (analyticRec) {
          const created = addCommittedMeasurement(analyticRec);
          lastArcMeasureId.value = created?.id ?? null;
          clearMeasureNotice();
          return;
        }
        const sp = resolveFirstPickSpace(snappedWorld);
        draftSpace.value = sp;
        lockedViewportId.value = sp.kind === 'viewport' ? sp.viewportId : null;
        draftPointsWorld.value = [snappedWorld];
        setSnapBase(snappedWorld, draftSpace.value);
        refreshActiveSnap();
        return;
      }
      if (!verifyLockedViewport(snappedWorld)) return;
      if (draftPointsWorld.value.length === 1) {
        const pStart = draftPointsWorld.value[0]!;
        if (Math.hypot(snappedWorld.x - pStart.x, snappedWorld.y - pStart.y) < 1e-6) {
          showMeasureNotice('起点与端点重合，请拾取不同的圆弧端点');
          return;
        }
        draftPointsWorld.value = [...draftPointsWorld.value, snappedWorld];
        setSnapBase(snappedWorld, draftSpace.value);
        refreshActiveSnap();
        return;
      }
      const pStart = draftPointsWorld.value[0]!;
      const pEnd = draftPointsWorld.value[1]!;
      if (
        Math.hypot(snappedWorld.x - pStart.x, snappedWorld.y - pStart.y) <= 1e-6 ||
        Math.hypot(snappedWorld.x - pEnd.x, snappedWorld.y - pEnd.y) <= 1e-6
      ) {
        showMeasureNotice('弧上点不可与起点或端点重合，请拾取不同的圆弧上一点');
        return;
      }
      const arc3 = viewer.measureDirectedArcFrom3PointsWorld(
        pStart,
        pEnd,
        snappedWorld,
        draftSpace.value ?? undefined,
      );
      const created = addCommittedMeasurement(arc3);
      lastArcMeasureId.value = created?.id ?? null;
      clearMeasureDraft();
      clearMeasureNotice();
      return;
    }
  }
}

function readSavedThemePreference(): ThemePreference {
  try {
    const saved = localStorage.getItem(THEME_STORAGE_KEY);
    if (saved === 'dark' || saved === 'light' || saved === 'gray') {
      return saved;
    }
  } catch {
    // Ignore storage access errors in restricted contexts.
  }
  return 'dark';
}

function applyThemeToDocument(): void {
  if (typeof document !== 'undefined') {
    const meta = document.querySelector<HTMLMetaElement>('meta[name="color-scheme"]');
    if (themePreference.value === 'gray') {
      // Never write 'gray' into <meta name="color-scheme">; native UI stays dark.
      meta?.setAttribute('content', 'dark');
      document.documentElement.setAttribute('data-theme', 'gray');
    } else {
      meta?.setAttribute('content', themePreference.value);
      document.documentElement.setAttribute('data-theme', themePreference.value);
    }
  }
  try {
    localStorage.setItem(THEME_STORAGE_KEY, themePreference.value);
  } catch {
    // Theme still applies to document even when persistence is unavailable.
  }
  if (viewer && !viewer.isDisposed()) {
    viewer.setTheme(resolvedTheme.value);
    if (compareMode.value === 'diff') {
      viewer.updateDiffCompare({ palette: resolveThemeDiffPalette() });
    } else if (compareMode.value === 'overlay' && overlaySheets.value.length > 0) {
      void syncMultiOverlayToViewer(false);
    }
    if (activeSceneKey.value) {
      void refreshSceneThumbnail(activeSceneKey.value);
    }
  }
  redrawSearchOverlay();
  redrawSnapOverlay();
  redrawRegistrationOverlay();
  cameraVersion.value += 1;
}

function setThemePreference(next: ThemePreference): void {
  themePreference.value = next;
  applyThemeToDocument();
}

function toggleBackgroundTheme(): void {
  const order: BackgroundTheme[] = ['dark', 'light', 'gray'];
  const idx = order.indexOf(resolvedTheme.value);
  const next = order[(idx + 1) % order.length] ?? 'dark';
  setThemePreference(next);
}

function setShowLineweight(next: boolean): void {
  showLineweight.value = next;
  if (viewer && !viewer.isDisposed()) {
    viewer.setShowLineweight(next);
  }
}

function setShowText(next: boolean): void {
  showText.value = next;
  if (viewer && !viewer.isDisposed()) {
    viewer.setShowText(next);
    if (activeSceneKey.value) {
      void refreshSceneThumbnail(activeSceneKey.value);
    }
  }
}

function setShowMinimap(next: boolean): void {
  showMinimap.value = next;
}

function setShowUcsIcon(next: boolean): void {
  showUcsIcon.value = next;
}

function setViewRotationDeg(deg: number): void {
  const normalized = ((deg % 360) + 360) % 360;
  viewRotationDeg.value = normalized;
  if (activeDocId.value) {
    docViewRotationDegMap.set(activeDocId.value, normalized);
  }
  if (viewer && !viewer.isDisposed()) {
    viewer.setViewRotationRad((normalized * Math.PI) / 180);
    syncCameraSnapshot();
  }
}

function syncViewRotationForDoc(docId: string | null): void {
  const nextDeg = docId ? (docViewRotationDegMap.get(docId) ?? 0) : 0;
  if (viewRotationDeg.value !== nextDeg) {
    viewRotationDeg.value = nextDeg;
  }
  const nextRad = (nextDeg * Math.PI) / 180;
  if (viewer && !viewer.isDisposed() && Math.abs(viewer.getViewRotationRad() - nextRad) > 1e-9) {
    viewer.setViewRotationRad(nextRad);
  }
}

function normalizeExtentsFromSummary(summary: ViewerSceneSummary): [number, number, number, number] {
  const extents = summary.head.wcsExtents;
  const totalPrims =
    summary.counts.lines + summary.counts.tris + summary.counts.texts + summary.counts.entities;
  const finite =
    Number.isFinite(extents[0]) &&
    Number.isFinite(extents[1]) &&
    Number.isFinite(extents[2]) &&
    Number.isFinite(extents[3]) &&
    extents[2] >= extents[0] &&
    extents[3] >= extents[1];
  const hasSpan = finite && (extents[2] > extents[0] || extents[3] > extents[1]);
  const hasPoint =
    finite &&
    (totalPrims > 0 || extents[0] !== 0 || extents[1] !== 0 || extents[2] !== 0 || extents[3] !== 0);
  if (hasSpan || hasPoint) {
    const spanX = extents[2] - extents[0];
    const spanY = extents[3] - extents[1];
    const pad = Math.max(spanX, spanY) > 0 ? Math.max(spanX, spanY) * 0.05 : 50;
    return [
      spanX > 0 ? extents[0] : extents[0] - pad,
      spanY > 0 ? extents[1] : extents[1] - pad,
      spanX > 0 ? extents[2] : extents[2] + pad,
      spanY > 0 ? extents[3] : extents[3] + pad,
    ];
  }
  return [-100, -100, 100, 100];
}

function syncCameraSnapshot(): void {
  if (!viewer || viewer.isDisposed()) {
    cameraViewBounds.value = null;
    redrawSearchOverlay();
    return;
  }
  const cam = viewer.getCamera();
  const bl = cam.screenToWorld(0, cam.viewportHeight);
  const tr = cam.screenToWorld(cam.viewportWidth, 0);
  cameraViewBounds.value = [
    Math.min(bl.x, tr.x),
    Math.min(bl.y, tr.y),
    Math.max(bl.x, tr.x),
    Math.max(bl.y, tr.y),
  ];
  redrawSearchOverlay();
  redrawSnapOverlay();
  redrawRegistrationOverlay();
  cameraVersion.value += 1;
}

function redrawSearchOverlay(): void {
  const overlay = searchOverlayCanvasRef.value;
  if (!overlay || !viewer || viewer.isDisposed()) {
    highlightDrawCount.value = 0;
    return;
  }
  highlightDrawCount.value = drawSearchHighlights(
    overlay,
    viewer.getCamera(),
    activeSearchMatch.value,
  );
}

function redrawSnapOverlay(): void {
  const overlay = snapOverlayCanvasRef.value;
  if (!overlay || !viewer || viewer.isDisposed()) {
    return;
  }
  drawSnapReticle(
    overlay,
    viewer.getCamera(),
    activeSnapResult.value,
    snapBasePoint.value,
    true,
  );
}

function refreshActiveSnap(): void {
  if (
    !viewer ||
    viewer.isDisposed() ||
    !snapEnabled.value ||
    !isSnapPickingContextActive.value ||
    !isPointerInCanvas ||
    !pointerWorld.value
  ) {
    activeSnapResult.value = null;
    redrawSnapOverlay();
    return;
  }
  viewer.querySnapAtWorld(
    pointerWorld.value.x,
    pointerWorld.value.y,
    snapBasePoint.value || lockedViewportId.value !== null
      ? {
          ...(snapBasePoint.value ? { basePointWorld: snapBasePoint.value } : {}),
          ...(lockedViewportId.value !== null ? { lockedViewportId: lockedViewportId.value } : {}),
        }
      : undefined,
  );
}

function setSnapEnabled(next: boolean): void {
  flushPendingPointerTelemetrySync();
  snapEnabled.value = next;
  if (viewer && !viewer.isDisposed()) {
    viewer.setSnapEnabled(next);
  }
  if (!next) {
    setSnapBase(null);
    activeSnapResult.value = null;
    redrawSnapOverlay();
  } else {
    refreshActiveSnap();
  }
}

function setSnapMask(next: number): void {
  const clamped = next & SNAP_MASK_ALL;
  snapMask.value = clamped;
  if (viewer && !viewer.isDisposed()) {
    viewer.setSnapMask(clamped);
  }
  refreshActiveSnap();
}

function setSnapAperturePx(next: number): void {
  if (!Number.isFinite(next)) return;
  const clamped = Math.min(24, Math.max(6, Math.round(next)));
  snapAperturePx.value = clamped;
  if (viewer && !viewer.isDisposed()) {
    viewer.setSnapAperturePx(clamped);
  }
  refreshActiveSnap();
}

function clearSnapBasePoint(): void {
  setSnapBase(null);
  refreshActiveSnap();
  redrawSnapOverlay();
}

function resolveWorldPointForMarkup(ev: { clientX: number; clientY: number }): [number, number] | null {
  if (!viewer || viewer.isDisposed() || !canvasRef.value) return null;
  const rect = canvasRef.value.getBoundingClientRect();
  const sx = ev.clientX - rect.left;
  const sy = ev.clientY - rect.top;
  if (snapEnabled.value) {
    const snapOpts =
      snapBasePoint.value || lockedViewportId.value !== null
        ? {
            ...(snapBasePoint.value ? { basePointWorld: snapBasePoint.value } : {}),
            ...(lockedViewportId.value !== null ? { lockedViewportId: lockedViewportId.value } : {}),
          }
        : undefined;
    const freshSnap = viewer.querySnapAtScreen(sx, sy, snapOpts);
    if (freshSnap) {
      return [freshSnap.x, freshSnap.y];
    }
  }
  const w = viewer.getCamera().screenToWorld(sx, sy);
  return [w.x, w.y];
}

function releaseCanvasPointerCaptureSafe(pointerId: number): void {
  const canvas = canvasRef.value;
  if (!canvas || typeof canvas.releasePointerCapture !== 'function') return;
  try {
    if (canvas.hasPointerCapture?.(pointerId)) {
      canvas.releasePointerCapture(pointerId);
    }
  } catch {
    // Ignore already-released pointer captures.
  }
}

function evictSearchIndexKey(key: string): void {
  searchIndexLoadedKeys.delete(key);
  if (lastCompletedSearchKey.startsWith(`${key}\0`)) {
    lastCompletedSearchKey = '';
  }
}

function dismissNarrowSnapPopoverOnCapture(): void {
  if (snapPopoverOpen.value && typeof window !== 'undefined' && window.innerWidth < 776) {
    handleSnapSettingsOpenUpdate(false);
  }
}

function handleCanvasPointerDownCapture(ev: PointerEvent): void {
  suppressNextCanvasClick = false;
  canvasPointerDownPos = { x: ev.clientX, y: ev.clientY, button: ev.button };
  if (ev.button !== 0 || !viewer || viewer.isDisposed() || !canvasRef.value) return;
  if (printCropActive.value) {
    suppressNextCanvasClick = true;
    dismissNarrowSnapPopoverOnCapture();
    ev.stopImmediatePropagation();
    ev.stopPropagation();
    ev.preventDefault();
    const rect = canvasRef.value.getBoundingClientRect();
    printCropPointerId = ev.pointerId;
    printCropStartX = ev.clientX - rect.left;
    printCropStartY = ev.clientY - rect.top;
    printCropRect.value = { x: ev.clientX, y: ev.clientY, width: 0, height: 0 };
    try {
      canvasRef.value.setPointerCapture?.(ev.pointerId);
    } catch {
      // Ignore synthetic PointerEvent capture errors.
    }
    return;
  }
  const rect = canvasRef.value.getBoundingClientRect();
  const cam = viewer.getCamera();
  const rawW = cam.screenToWorld(ev.clientX - rect.left, ev.clientY - rect.top);
  const tolWorld = Math.max(1e-4, 10 / Math.max(1e-6, cam.scale));

  // 1. Blue Control Grip drag ONLY on the currently selected & editable markup (works in BOTH Markup & Pan modes)
  const canTryGripDrag =
    !(ev.altKey && snapEnabled.value && !twoPointCalActive.value) &&
    selectedMarkupId.value !== null &&
    markupsVisible.value &&
    !measureActive.value &&
    !twoPointCalActive.value &&
    !registrationWizard.value?.active &&
    (markupActive.value || activeTool.value === 'pan') &&
    markupDraftPointsWcs.value.length === 0 &&
    !markupPendingReviewRegion.value;
  if (canTryGripDrag && selectedMarkupId.value) {
    const selectedItem = markupManager.get(selectedMarkupId.value);
    if (canEditOrDeleteMarkup(selectedItem)) {
      const hit = markupManager.hitTest(rawW.x, rawW.y, tolWorld, activeLayoutName.value, {
        isPointInViewport: isPointInViewportWcs,
        cameraScale: cam.scale,
        cameraRotationRad: cam.rotationRad,
      });
      if (hit && hit.hitType === 'grip' && hit.annotationId === selectedMarkupId.value) {
        suppressNextCanvasClick = true;
        dismissNarrowSnapPopoverOnCapture();
        ev.stopPropagation();
        try {
          canvasRef.value.setPointerCapture?.(ev.pointerId);
        } catch {
          // Synthetic PointerEvent in jsdom/headless tests may not be capturable.
        }
        markupManager.beginGripDrag(hit.annotationId, hit.gripId);
        markupGripPointerId = ev.pointerId;
        markupVersion.value += 1;
        return;
      }
    }
  }

  if (!markupActive.value) return;

  // 2. Freehand / Highlighter continuous stroke drawing suppresses canvas pan (yield to Alt+Click base-point anchor)
  if (
    !(ev.altKey && snapEnabled.value && !twoPointCalActive.value) &&
    canCreateAnnotation.value &&
    (markupKind.value === 'freehand' || markupKind.value === 'highlighter')
  ) {
    suppressNextCanvasClick = true;
    dismissNarrowSnapPopoverOnCapture();
    ev.stopPropagation();
    try {
      canvasRef.value.setPointerCapture?.(ev.pointerId);
    } catch {
      // Ignore synthetic PointerEvent capture errors.
    }
    const pt = resolveWorldPointForMarkup(ev) ?? [rawW.x, rawW.y];
    markupDraftAnchor.value = viewer.resolveMarkupAnchorAtWorld(pt[0], pt[1]);
    markupDraftPointsWcs.value = [pt];
    markupCursorWorld.value = pt;
    markupFreehandPointerId = ev.pointerId;
    markupVersion.value += 1;
    return;
  }

  // 3. Press-and-drag 28px-step freehand cloud on rev-cloud-poly & Stage-1 freehand-cloud of rev-cloud-leader
  const isFreehandCloudDragMode =
    markupKind.value === 'rev-cloud-poly' ||
    (markupKind.value === 'rev-cloud-leader' &&
      !markupPendingReviewRegion.value &&
      markupReviewShape.value === 'freehand-cloud');
  if (
    !(ev.altKey && snapEnabled.value && !twoPointCalActive.value) &&
    canCreateAnnotation.value &&
    markupDraftPointsWcs.value.length === 0 &&
    isFreehandCloudDragMode
  ) {
    dismissNarrowSnapPopoverOnCapture();
    ev.stopImmediatePropagation();
    ev.stopPropagation();
    try {
      canvasRef.value.setPointerCapture?.(ev.pointerId);
    } catch {
      // Ignore synthetic PointerEvent capture errors.
    }
    const pt: [number, number] = resolveWorldPointForMarkup(ev) ?? [rawW.x, rawW.y];
    markupDraftAnchor.value = viewer.resolveMarkupAnchorAtWorld(pt[0], pt[1]);
    markupCloudDragPointerId = ev.pointerId;
    markupCloudDragStartScreen = { x: ev.clientX, y: ev.clientY };
    markupCloudDragActive = false;
    markupCloudDragLeftStart = false;
    markupCloudDragChordLen = currentMarkupCloudChordLen(28);
    markupCloudDragPointsWcs.value = [pt];
    markupCursorWorld.value = pt;
    return;
  }

  // 4. Press-and-drag Stage-1 geometric review region (rect-cloud | rect | ellipse | circle)
  if (
    !(ev.altKey && snapEnabled.value && !twoPointCalActive.value) &&
    canCreateAnnotation.value &&
    markupDraftPointsWcs.value.length === 0 &&
    markupKind.value === 'rev-cloud-leader' &&
    !markupPendingReviewRegion.value &&
    markupReviewShape.value !== 'freehand-cloud'
  ) {
    dismissNarrowSnapPopoverOnCapture();
    ev.stopImmediatePropagation();
    ev.stopPropagation();
    try {
      canvasRef.value.setPointerCapture?.(ev.pointerId);
    } catch {
      // Ignore synthetic PointerEvent capture errors.
    }
    const pt: [number, number] = resolveWorldPointForMarkup(ev) ?? [rawW.x, rawW.y];
    markupDraftAnchor.value = viewer.resolveMarkupAnchorAtWorld(pt[0], pt[1]);
    markupReviewShapeDragPointerId = ev.pointerId;
    markupReviewShapeDragStartScreen = { x: ev.clientX, y: ev.clientY };
    markupReviewShapeDragActive = false;
    markupDraftPointsWcs.value = [pt];
    markupCursorWorld.value = pt;
    return;
  }

  // 5. Press-and-drag 2-point geometric markup shapes (line | rect | ellipse | arrow | circle | rev-cloud-rect)
  if (
    !(ev.altKey && snapEnabled.value && !twoPointCalActive.value) &&
    canCreateAnnotation.value &&
    markupDraftPointsWcs.value.length === 0 &&
    TWO_POINT_DRAG_KINDS.has(markupKind.value)
  ) {
    dismissNarrowSnapPopoverOnCapture();
    ev.stopImmediatePropagation();
    ev.stopPropagation();
    try {
      canvasRef.value.setPointerCapture?.(ev.pointerId);
    } catch {
      // Ignore synthetic PointerEvent capture errors.
    }
    const pt: [number, number] = resolveWorldPointForMarkup(ev) ?? [rawW.x, rawW.y];
    markupDraftAnchor.value = viewer.resolveMarkupAnchorAtWorld(pt[0], pt[1]);
    markupShapeDragPointerId = ev.pointerId;
    markupShapeDragStartScreen = { x: ev.clientX, y: ev.clientY };
    markupShapeDragActive = false;
    markupDraftPointsWcs.value = [pt];
    markupCursorWorld.value = pt;
  }
}

function handleCanvasPointerMove(ev: PointerEvent): void {
  if (!viewer || viewer.isDisposed() || !canvasRef.value) return;
  const moveRect = canvasRef.value.getBoundingClientRect();
  lastPointerScreen = { x: ev.clientX - moveRect.left, y: ev.clientY - moveRect.top };
  if (printCropActive.value && printCropPointerId === ev.pointerId) {
    const rect = moveRect;
    const curX = ev.clientX - rect.left;
    const curY = ev.clientY - rect.top;
    printCropRect.value = {
      x: rect.left + Math.min(printCropStartX, curX),
      y: rect.top + Math.min(printCropStartY, curY),
      width: Math.abs(curX - printCropStartX),
      height: Math.abs(curY - printCropStartY),
    };
    return;
  }
  const rect = canvasRef.value.getBoundingClientRect();
  const cam = viewer.getCamera();
  const rawW = cam.screenToWorld(ev.clientX - rect.left, ev.clientY - rect.top);

  if (markupGripPointerId === ev.pointerId && markupManager.getActiveGripDrag()) {
    const pt = resolveWorldPointForMarkup(ev) ?? [rawW.x, rawW.y];
    const preview = markupManager.updateGripDrag(pt[0], pt[1]);
    const drag = markupManager.getActiveGripDrag();
    if (preview && drag) {
      const serverId = resolveAnnotationServerId(drag.annotationId);
      if (!serverId.startsWith('local-ann-')) {
        collabClient?.sendGripDrag(serverId, { params: preview }, true);
      }
    }
    markupVersion.value += 1;
    return;
  }

  if (markupFreehandPointerId === ev.pointerId) {
    const pt: [number, number] = [rawW.x, rawW.y];
    const pts = markupDraftPointsWcs.value;
    const prev = pts[pts.length - 1];
    const minDist = Math.max(1e-5, 2 / Math.max(1e-6, cam.scale));
    if (!prev || Math.hypot(pt[0] - prev[0], pt[1] - prev[1]) >= minDist) {
      markupDraftPointsWcs.value = [...pts, pt];
    }
    markupCursorWorld.value = pt;
    return;
  }

  if (markupCloudDragPointerId === ev.pointerId) {
    const pt: [number, number] = [rawW.x, rawW.y];
    const startScr = markupCloudDragStartScreen;
    const distFromStartPx = startScr
      ? Math.hypot(ev.clientX - startScr.x, ev.clientY - startScr.y)
      : 0;
    if (!markupCloudDragActive && distFromStartPx >= 5) {
      markupCloudDragActive = true;
    }
    if (markupCloudDragActive) {
      if (distFromStartPx >= 28) {
        markupCloudDragLeftStart = true;
      }
      const pts = [...markupCloudDragPointsWcs.value];
      const prev = pts[pts.length - 1];
      const stepWorld = Math.max(1e-5, markupCloudDragChordLen);
      if (prev) {
        const segDist = Math.hypot(pt[0] - prev[0], pt[1] - prev[1]);
        if (segDist >= stepWorld) {
          const steps = Math.min(32, Math.floor(segDist / stepWorld));
          for (let k = 1; k <= steps; k += 1) {
            const frac = (k * stepWorld) / segDist;
            pts.push([prev[0] + (pt[0] - prev[0]) * frac, prev[1] + (pt[1] - prev[1]) * frac]);
          }
          markupCloudDragPointsWcs.value = pts;
        }
      }
      markupCursorWorld.value = pt;

      // Auto-close when returning within < 28 CSS px of start point after >= 3 vertices
      if (markupCloudDragLeftStart && pts.length >= 3 && distFromStartPx < 28) {
        const first = pts[0]!;
        const last = pts[pts.length - 1]!;
        const closeDist = Math.hypot(first[0] - last[0], first[1] - last[1]);
        if (closeDist > stepWorld * 1.3) {
          const closeSteps = Math.min(16, Math.floor(closeDist / stepWorld));
          for (let k = 1; k <= closeSteps; k += 1) {
            const frac = (k * stepWorld) / closeDist;
            pts.push([last[0] + (first[0] - last[0]) * frac, last[1] + (first[1] - last[1]) * frac]);
          }
        }
        const anchor = markupDraftAnchor.value;
        const chordLen = markupCloudDragChordLen;
        releaseCanvasPointerCaptureSafe(ev.pointerId);
        markupCloudDragPointerId = null;
        markupCloudDragStartScreen = null;
        markupCloudDragActive = false;
        markupCloudDragLeftStart = false;
        markupCloudDragPointsWcs.value = [];
        suppressNextCanvasClick = true;

        if (anchor && markupKind.value === 'rev-cloud-poly') {
          const style: MarkupStyle = { ...buildCurrentMarkupStyle(), closed: true };
          const params = buildMarkupParams('rev-cloud-poly', pts, {
            worldUnitScale: currentMarkupWorldScale(),
            chordLen,
            closed: true,
          });
          finalizeNewMarkup('rev-cloud-poly', pts, anchor, '', {
            docId: activeDrawing.value?.docId ?? null,
            revId: activeDrawing.value?.revId ?? undefined,
            layoutId: activeLayout.value?.layoutId ?? undefined,
            layoutName: activeLayoutName.value,
            style,
            params,
          });
          clearMarkupDraft();
        } else if (anchor && markupKind.value === 'rev-cloud-leader') {
          markupReviewTextColor.value = 'contrast';
          markupPendingReviewRegion.value = {
            shape: 'freehand-cloud',
            points: pts,
            chordLen,
            worldUnitScale: currentMarkupWorldScale(),
            closed: true,
            colorKey: markupColor.value,
            anchor,
            style: { ...buildCurrentMarkupStyle(), regionShape: 'freehand-cloud', closed: true },
          };
          markupCursorWorld.value = pt;
        }
      }
    }
    return;
  }

  if (markupReviewShapeDragPointerId === ev.pointerId) {
    const pt: [number, number] = resolveWorldPointForMarkup(ev) ?? [rawW.x, rawW.y];
    const startScr = markupReviewShapeDragStartScreen;
    if (
      !markupReviewShapeDragActive &&
      startScr &&
      Math.hypot(ev.clientX - startScr.x, ev.clientY - startScr.y) >= 5
    ) {
      markupReviewShapeDragActive = true;
    }
    if (markupReviewShapeDragActive) {
      markupCursorWorld.value = pt;
    }
    return;
  }

  if (markupShapeDragPointerId === ev.pointerId) {
    const pt: [number, number] = resolveWorldPointForMarkup(ev) ?? [rawW.x, rawW.y];
    const startScr = markupShapeDragStartScreen;
    if (
      !markupShapeDragActive &&
      startScr &&
      Math.hypot(ev.clientX - startScr.x, ev.clientY - startScr.y) >= 5
    ) {
      markupShapeDragActive = true;
    }
    if (markupShapeDragActive) {
      markupCursorWorld.value = pt;
    }
    return;
  }

  if (markupActive.value && (markupDraftPointsWcs.value.length > 0 || markupPendingReviewRegion.value !== null)) {
    markupCursorWorld.value = resolveWorldPointForMarkup(ev) ?? [rawW.x, rawW.y];
  }
}

function handleCanvasPointerUp(ev: PointerEvent): void {
  if (isCanvasPanning.value) {
    isCanvasPanning.value = false;
  }
  if (printCropActive.value && printCropPointerId === ev.pointerId && viewer && !viewer.isDisposed() && canvasRef.value) {
    releaseCanvasPointerCaptureSafe(ev.pointerId);
    printCropPointerId = null;
    const rect = canvasRef.value.getBoundingClientRect();
    const endX = ev.clientX - rect.left;
    const endY = ev.clientY - rect.top;
    if (Math.abs(endX - printCropStartX) >= 8 && Math.abs(endY - printCropStartY) >= 8) {
      const p0 = viewer.screenToWcs(printCropStartX, printCropStartY);
      const p1 = viewer.screenToWcs(endX, endY);
      printWindowCropBbox.value = [
        Math.min(p0.x, p1.x),
        Math.min(p0.y, p1.y),
        Math.max(p0.x, p1.x),
        Math.max(p0.y, p1.y),
      ];
    }
    printCropRect.value = null;
    printCropActive.value = false;
    // Defer modal reopen to the next macrotask so the mouseup/click following pointerup
    // does not trigger native <dialog closedby="any"> light-dismiss on the backdrop.
    setTimeout(() => {
      if (!componentUnmounted) {
        printDialogOpen.value = true;
      }
    }, 0);
    return;
  }
  if (markupGripPointerId === ev.pointerId) {
    releaseCanvasPointerCaptureSafe(ev.pointerId);
    markupGripPointerId = null;
    const activeDragBefore = markupManager.getActiveGripDrag();
    const commit = markupManager.commitGripDrag();
    if (activeDragBefore) {
      const serverId = resolveAnnotationServerId(activeDragBefore.annotationId);
      if (!serverId.startsWith('local-ann-')) {
        collabClient?.sendGripDrag(serverId, { params: [] }, false);
      }
    }
    flushAfterGripDragEnded(activeDragBefore?.annotationId ?? null, Boolean(commit));
    markupVersion.value += 1;
    if (commit) {
      persistPatchedAnnotation(commit.annotationId, commit.baseRev, {
        geometry: { params: commit.nextParams },
      });
    }
    return;
  }

  if (markupFreehandPointerId === ev.pointerId) {
    releaseCanvasPointerCaptureSafe(ev.pointerId);
    markupFreehandPointerId = null;
    const pts = markupDraftPointsWcs.value;
    if (pts.length >= 2 && markupDraftAnchor.value) {
      finalizeNewMarkup(markupKind.value, pts, markupDraftAnchor.value);
    } else {
      // Stationary tap without a stroke: allow the subsequent click to select existing annotations.
      suppressNextCanvasClick = false;
    }
    clearMarkupDraft();
    return;
  }

  if (markupCloudDragPointerId === ev.pointerId) {
    releaseCanvasPointerCaptureSafe(ev.pointerId);
    const wasDragging = markupCloudDragActive;
    const leftStart = markupCloudDragLeftStart;
    const startScr = markupCloudDragStartScreen;
    const chordLen = markupCloudDragChordLen;
    const pts = [...markupCloudDragPointsWcs.value];
    const anchor = markupDraftAnchor.value;
    markupCloudDragPointerId = null;
    markupCloudDragStartScreen = null;
    markupCloudDragActive = false;
    markupCloudDragLeftStart = false;
    markupCloudDragPointsWcs.value = [];

    if (!wasDragging) {
      markupDraftAnchor.value = null;
      markupCursorWorld.value = null;
      suppressNextCanvasClick = false;
      return;
    }

    suppressNextCanvasClick = true;
    let endPt: [number, number] | null = null;
    if (viewer && !viewer.isDisposed() && canvasRef.value) {
      const rect = canvasRef.value.getBoundingClientRect();
      const rawW = viewer.getCamera().screenToWorld(ev.clientX - rect.left, ev.clientY - rect.top);
      endPt = [rawW.x, rawW.y];
      const prev = pts[pts.length - 1];
      if (!prev || Math.hypot(endPt[0] - prev[0], endPt[1] - prev[1]) > 1e-6) {
        pts.push(endPt);
      }
    }
    const distFromStartPx = startScr
      ? Math.hypot(ev.clientX - startScr.x, ev.clientY - startScr.y)
      : Infinity;
    const shouldClose = leftStart && pts.length >= 3 && distFromStartPx < 28;
    if (pts.length >= 2 && anchor) {
      if (markupKind.value === 'rev-cloud-poly') {
        const style: MarkupStyle = { ...buildCurrentMarkupStyle(), closed: shouldClose };
        const params = buildMarkupParams('rev-cloud-poly', pts, {
          worldUnitScale: currentMarkupWorldScale(),
          chordLen,
          closed: shouldClose,
        });
        finalizeNewMarkup('rev-cloud-poly', pts, anchor, '', {
          docId: activeDrawing.value?.docId ?? null,
          revId: activeDrawing.value?.revId ?? undefined,
          layoutId: activeLayout.value?.layoutId ?? undefined,
          layoutName: activeLayoutName.value,
          style,
          params,
        });
        clearMarkupDraft();
        return;
      }
      if (markupKind.value === 'rev-cloud-leader') {
        markupReviewTextColor.value = 'contrast';
        markupPendingReviewRegion.value = {
          shape: 'freehand-cloud',
          points: pts,
          chordLen,
          worldUnitScale: currentMarkupWorldScale(),
          closed: shouldClose,
          colorKey: markupColor.value,
          anchor,
          style: { ...buildCurrentMarkupStyle(), regionShape: 'freehand-cloud', closed: shouldClose },
        };
        markupCursorWorld.value = endPt ?? pts[pts.length - 1] ?? null;
        return;
      }
    }
    clearMarkupDraft();
    return;
  }

  if (markupReviewShapeDragPointerId === ev.pointerId) {
    releaseCanvasPointerCaptureSafe(ev.pointerId);
    const wasDragging = markupReviewShapeDragActive;
    const p0 = markupDraftPointsWcs.value[0];
    const anchor = markupDraftAnchor.value;
    markupReviewShapeDragPointerId = null;
    markupReviewShapeDragStartScreen = null;
    markupReviewShapeDragActive = false;

    if (!wasDragging) {
      // Preserve click-click fallback when pointer did not drag >= 5px
      markupDraftPointsWcs.value = [];
      markupDraftAnchor.value = null;
      markupCursorWorld.value = null;
      suppressNextCanvasClick = false;
      return;
    }

    suppressNextCanvasClick = true;
    let p1: [number, number] | null = markupCursorWorld.value;
    if (viewer && !viewer.isDisposed() && canvasRef.value) {
      const rect = canvasRef.value.getBoundingClientRect();
      const rawW = viewer.getCamera().screenToWorld(ev.clientX - rect.left, ev.clientY - rect.top);
      p1 = resolveWorldPointForMarkup(ev) ?? [rawW.x, rawW.y];
    }
    markupDraftPointsWcs.value = [];
    if (p0 && p1 && anchor) {
      const shape = markupReviewShape.value;
      const dx = Math.abs(p1[0] - p0[0]);
      const dy = Math.abs(p1[1] - p0[1]);
      const isValidRegion =
        shape === 'rect' || shape === 'rect-cloud'
          ? dx > 1e-6 && dy > 1e-6
          : Math.hypot(dx, dy) > 1e-6;
      if (isValidRegion) {
        const chordLen = currentMarkupCloudChordLen(32);
        markupReviewTextColor.value = 'contrast';
        markupPendingReviewRegion.value = {
          shape,
          points: [p0, p1],
          chordLen,
          worldUnitScale: currentMarkupWorldScale(),
          closed: true,
          colorKey: markupColor.value,
          anchor,
          style: { ...buildCurrentMarkupStyle(), regionShape: shape, closed: true },
        };
        markupCursorWorld.value = p1;
        return;
      }
      clearMarkupDraft();
      if (shape === 'rect' || shape === 'rect-cloud') {
        flashMarkupTransientHint('请拖动或在对角位置点击两点，避免水平或垂直共线');
      }
      return;
    }
    clearMarkupDraft();
    return;
  }

  if (markupShapeDragPointerId === ev.pointerId) {
    releaseCanvasPointerCaptureSafe(ev.pointerId);
    const wasDragging = markupShapeDragActive;
    const p0 = markupDraftPointsWcs.value[0];
    const anchor = markupDraftAnchor.value;
    markupShapeDragPointerId = null;
    markupShapeDragStartScreen = null;
    markupShapeDragActive = false;

    if (!wasDragging) {
      // Preserve click-click fallback & idle hit selection when pointer did not drag >= 5px
      markupDraftPointsWcs.value = [];
      markupDraftAnchor.value = null;
      markupCursorWorld.value = null;
      suppressNextCanvasClick = false;
      return;
    }

    suppressNextCanvasClick = true;
    let p1: [number, number] | null = markupCursorWorld.value;
    if (viewer && !viewer.isDisposed() && canvasRef.value) {
      const rect = canvasRef.value.getBoundingClientRect();
      const rawW = viewer.getCamera().screenToWorld(ev.clientX - rect.left, ev.clientY - rect.top);
      p1 = resolveWorldPointForMarkup(ev) ?? [rawW.x, rawW.y];
    }
    if (p0 && p1 && anchor) {
      const kind = markupKind.value;
      const dx = Math.abs(p1[0] - p0[0]);
      const dy = Math.abs(p1[1] - p0[1]);
      const isValidShape =
        kind === 'rect' || kind === 'rev-cloud-rect'
          ? dx > 1e-6 && dy > 1e-6
          : Math.hypot(dx, dy) > 1e-6;
      if (isValidShape) {
        finalizeNewMarkup(kind, [p0, p1], anchor);
      }
    }
    clearMarkupDraft();
  }
}

function handleCanvasPointerCancel(ev: PointerEvent): void {
  if (isCanvasPanning.value) {
    isCanvasPanning.value = false;
  }
  // Only reset suppressNextCanvasClick on a true pointercancel (which emits no click);
  // lostpointercapture fires after pointerup releases capture and BEFORE the synthesized click.
  if (ev.type === 'pointercancel') {
    suppressNextCanvasClick = false;
  }
  if (markupGripPointerId === ev.pointerId) {
    releaseCanvasPointerCaptureSafe(ev.pointerId);
    markupGripPointerId = null;
    const activeDragBefore = markupManager.getActiveGripDrag();
    if (markupManager.cancelGripDrag()) {
      if (activeDragBefore) {
        const serverId = resolveAnnotationServerId(activeDragBefore.annotationId);
        if (!serverId.startsWith('local-ann-')) {
          collabClient?.sendGripDrag(serverId, { params: [] }, false);
        }
      }
      flushAfterGripDragEnded(activeDragBefore?.annotationId ?? null, false);
      markupVersion.value += 1;
    }
  }
  if (markupFreehandPointerId === ev.pointerId) {
    releaseCanvasPointerCaptureSafe(ev.pointerId);
    clearMarkupDraft();
  }
  if (markupCloudDragPointerId === ev.pointerId) {
    releaseCanvasPointerCaptureSafe(ev.pointerId);
    if (markupCloudDragActive) {
      clearMarkupDraft();
    } else {
      markupCloudDragPointerId = null;
      markupCloudDragStartScreen = null;
      markupCloudDragLeftStart = false;
      markupCloudDragPointsWcs.value = [];
      markupDraftAnchor.value = null;
      markupCursorWorld.value = null;
    }
  }
  if (markupReviewShapeDragPointerId === ev.pointerId) {
    releaseCanvasPointerCaptureSafe(ev.pointerId);
    if (markupReviewShapeDragActive) {
      clearMarkupDraft();
    } else {
      markupReviewShapeDragPointerId = null;
      markupReviewShapeDragStartScreen = null;
      markupDraftPointsWcs.value = [];
      markupDraftAnchor.value = null;
      markupCursorWorld.value = null;
    }
  }
  if (markupShapeDragPointerId === ev.pointerId) {
    releaseCanvasPointerCaptureSafe(ev.pointerId);
    if (markupShapeDragActive) {
      clearMarkupDraft();
    } else {
      markupShapeDragPointerId = null;
      markupShapeDragStartScreen = null;
      markupDraftPointsWcs.value = [];
      markupDraftAnchor.value = null;
      markupCursorWorld.value = null;
    }
  }
}

let lastCloudClickCloseState: CloudClickCloseState | null = null;

function handleMarkupPickAtClick(ev: MouseEvent): void {
  if (!viewer || viewer.isDisposed() || !canvasRef.value) return;
  const rect = canvasRef.value.getBoundingClientRect();
  const cam = viewer.getCamera();
  const rawW = cam.screenToWorld(ev.clientX - rect.left, ev.clientY - rect.top);
  const pt = resolveWorldPointForMarkup(ev) ?? [rawW.x, rawW.y];
  if (markupDraftPointsWcs.value.length === 0 && lastCloudClickCloseState !== null) {
    const [curSx, curSy] = cam.worldToScreen(pt[0], pt[1]);
    const isTrailingDblClick = shouldConsumePostCloudCloseClick(
      lastCloudClickCloseState,
      curSx,
      curSy,
      performance.now(),
      ev.detail,
    );
    lastCloudClickCloseState = null;
    if (isTrailingDblClick) {
      return;
    }
  }
  if (inlineMarkupEditor.value) {
    const activeEd = inlineMarkupEditor.value;
    if (activeEd.value.trim().length > 0) {
      handleCommitInlineMarkupText();
      return;
    }
    if (activeEd.kind === 'rev-cloud-leader' && activeEd.reviewRegion) {
      // Reposition empty Stage-3 callout box cleanly to the newly clicked location
      const region = activeEd.reviewRegion;
      inlineMarkupEditor.value = null;
      openInlineTextDraft('rev-cloud-leader', [...region.points, pt], region.anchor, pt, false, region);
      return;
    }
    if (activeEd.kind === 'text') {
      inlineMarkupEditor.value = null;
      return;
    }
    cancelInlineMarkupEditor(true);
    return;
  }
  const tolWorld = Math.max(1e-4, 9 / Math.max(1e-6, cam.scale));

  // If no draft is in progress, allow clicking an existing markup body to select & expose blue Grips.
  if (
    markupDraftPointsWcs.value.length === 0 &&
    !markupPendingReviewRegion.value &&
    markupsVisible.value
  ) {
    const hit = markupManager.hitTest(rawW.x, rawW.y, tolWorld, activeLayoutName.value, {
      isPointInViewport: isPointInViewportWcs,
      cameraScale: cam.scale,
      cameraRotationRad: cam.rotationRad,
    });
    if (hit) {
      const hitItem = markupManager.get(hit.annotationId);
      if (hit.annotationId !== selectedMarkupId.value) {
        selectedMarkupId.value = hit.annotationId;
        markupManager.select(hit.annotationId);
        markupVersion.value += 1;
        if (hitItem?.kind === 'photo-pin' && (hitItem.attachments?.length ?? 0) > 0) {
          void handleOpenPhotoLightbox({ item: hitItem, index: 0 });
        }
        return;
      }
      if (hitItem?.kind === 'photo-pin' && (hitItem.attachments?.length ?? 0) > 0) {
        void handleOpenPhotoLightbox({ item: hitItem, index: 0 });
        return;
      }
    }
  }

  if (!canCreateAnnotation.value) return;
  if (markupKind.value === 'freehand' || markupKind.value === 'highlighter') return;

  if (markupKind.value === 'photo-pin') {
    closePhotoPinComposer();
    const anchor = viewer.resolveMarkupAnchorAtWorld(pt[0], pt[1]);
    photoPinComposer.value = {
      point: pt,
      anchor,
      style: buildCurrentMarkupStyle(),
      docId: activeDrawing.value?.docId ?? null,
      revId: activeDrawing.value?.revId ?? undefined,
      layoutId: activeLayout.value?.layoutId ?? undefined,
      layoutName: activeLayoutName.value,
      caption: '',
      uploading: false,
      files: [],
    };
    return;
  }

  if (markupKind.value === 'stamp') {
    const anchor = viewer.resolveMarkupAnchorAtWorld(pt[0], pt[1]);
    finalizeNewMarkup('stamp', [pt], anchor);
    return;
  }

  if (markupKind.value === 'text') {
    const anchor = viewer.resolveMarkupAnchorAtWorld(pt[0], pt[1]);
    openInlineTextDraft('text', [pt], anchor, pt, false);
    return;
  }

  // Review Stage 2 click: anchor text box at clicked point and open non-blocking review text composer
  if (markupKind.value === 'rev-cloud-leader' && markupPendingReviewRegion.value) {
    const region = markupPendingReviewRegion.value;
    openInlineTextDraft('rev-cloud-leader', [...region.points, pt], region.anchor, pt, false, region);
    clearMarkupDraft();
    return;
  }

  if (markupDraftPointsWcs.value.length === 0) {
    markupDraftAnchor.value = viewer.resolveMarkupAnchorAtWorld(pt[0], pt[1]);
    markupDraftPointsWcs.value = [pt];
    markupCursorWorld.value = pt;
    return;
  }

  const dedupeEps = Math.max(1e-5, 2 / Math.max(1e-6, cam.scale));
  const lastDraftPt = markupDraftPointsWcs.value[markupDraftPointsWcs.value.length - 1];
  const isDuplicateClick =
    lastDraftPt !== undefined && Math.hypot(pt[0] - lastDraftPt[0], pt[1] - lastDraftPt[1]) <= dedupeEps;

  // Multi-vertex tools keep accumulating distinct vertices until dblclick / Enter / right-click / click-back-to-start
  if (
    markupKind.value === 'polyline' ||
    markupKind.value === 'polygon' ||
    markupKind.value === 'rev-cloud-poly'
  ) {
    if (markupKind.value === 'rev-cloud-poly' && markupDraftPointsWcs.value.length >= 3) {
      const first = markupDraftPointsWcs.value[0]!;
      const [fSx, fSy] = cam.worldToScreen(first[0], first[1]);
      const [cSx, cSy] = cam.worldToScreen(pt[0], pt[1]);
      if (Math.hypot(cSx - fSx, cSy - fSy) <= 14) {
        commitMultiVertexMarkupDraft();
        lastCloudClickCloseState = {
          atMs: performance.now(),
          screenX: cSx,
          screenY: cSy,
        };
        return;
      }
    }
    if (!isDuplicateClick) {
      markupDraftPointsWcs.value = [...markupDraftPointsWcs.value, pt];
    }
    markupCursorWorld.value = pt;
    return;
  }

  if (isDuplicateClick) return;

  const nextPts: Array<[number, number]> = [...markupDraftPointsWcs.value, pt];
  const anchor = markupDraftAnchor.value ?? viewer.resolveMarkupAnchorAtWorld(pt[0], pt[1]);

  // Review Stage 1 click-click fallback: 2nd click finishes region and transitions to Stage 2
  if (markupKind.value === 'rev-cloud-leader') {
    const shape = markupReviewShape.value;
    const p0 = nextPts[0];
    const p1 = nextPts[1];
    if (
      p0 &&
      p1 &&
      (shape === 'rect' || shape === 'rect-cloud') &&
      (Math.abs(p1[0] - p0[0]) <= 1e-6 || Math.abs(p1[1] - p0[1]) <= 1e-6)
    ) {
      flashMarkupTransientHint('请拖动或在对角位置点击两点，避免水平或垂直共线');
      return;
    }
    const chordLen = currentMarkupCloudChordLen(shape === 'freehand-cloud' ? 28 : 32);
    const closed = shape === 'freehand-cloud' ? nextPts.length >= 3 : true;
    markupReviewTextColor.value = 'contrast';
    markupPendingReviewRegion.value = {
      shape,
      points: nextPts,
      chordLen,
      worldUnitScale: currentMarkupWorldScale(),
      closed,
      colorKey: markupColor.value,
      anchor,
      style: { ...buildCurrentMarkupStyle(), regionShape: shape, closed },
    };
    markupDraftPointsWcs.value = [];
    markupCursorWorld.value = pt;
    return;
  }

  // 2-point tools
  if (markupKind.value === 'leader-arrow' || markupKind.value === 'leader-ortho') {
    openInlineTextDraft(markupKind.value, nextPts, anchor, pt, true);
    clearMarkupDraft();
    return;
  }
  finalizeNewMarkup(markupKind.value, nextPts, anchor);
  clearMarkupDraft();
}

function handleCanvasPointerDown(ev: PointerEvent): void {
  flushPendingPointerTelemetrySync();
  canvasPointerDownPos = { x: ev.clientX, y: ev.clientY, button: ev.button };
  if (
    activeView.value === 'workbench' &&
    hasActiveDrawing.value &&
    !printCropActive.value &&
    (ev.button === 1 || (ev.button === 0 && !ev.altKey && !isCanvasCrosshairMode.value))
  ) {
    isCanvasPanning.value = true;
  }
}

function handleCanvasPointerLeave(): void {
  cancelPointerTelemetryRaf();
  if (isCanvasPanning.value) {
    isCanvasPanning.value = false;
  }
  isPointerInCanvas = false;
  lastPointerScreen = null;
  hoverMeasureSpace.value = null;
  if (activeSnapResult.value !== null) {
    activeSnapResult.value = null;
    redrawSnapOverlay();
  }
}

function handleCanvasClick(ev: MouseEvent): void {
  flushPendingPointerTelemetrySync();
  if (suppressNextCanvasClick) {
    suppressNextCanvasClick = false;
    return;
  }
  if (!viewer || viewer.isDisposed()) return;
  const canvas = canvasRef.value;
  if (!canvas) return;
  isPointerInCanvas = true;

  if (registrationWizard.value?.active) {
    if (
      canvasPointerDownPos &&
      (canvasPointerDownPos.button !== 0 ||
        Math.hypot(ev.clientX - canvasPointerDownPos.x, ev.clientY - canvasPointerDownPos.y) > 5)
    ) {
      return;
    }
    const rect = canvas.getBoundingClientRect();
    handleRegistrationPickAtScreen(ev.clientX - rect.left, ev.clientY - rect.top);
    return;
  }

  if (ev.altKey && snapEnabled.value && !twoPointCalActive.value) {
    if (
      canvasPointerDownPos &&
      (canvasPointerDownPos.button !== 0 ||
        Math.hypot(ev.clientX - canvasPointerDownPos.x, ev.clientY - canvasPointerDownPos.y) > 5)
    ) {
      return;
    }
    const rect = canvas.getBoundingClientRect();
    const rawWorld = viewer
      .getCamera()
      .screenToWorld(ev.clientX - rect.left, ev.clientY - rect.top);
    // Run a fresh synchronous snap query at click time (including current basePointWorld & lockedViewportId)
    // so keyboard zoom/fit or re-anchoring onto a perpendicular foot never stores stale/raw coordinates.
    const freshHit = viewer.querySnapAtWorld(
      rawWorld.x,
      rawWorld.y,
      snapBasePoint.value || lockedViewportId.value !== null
        ? {
            ...(snapBasePoint.value ? { basePointWorld: snapBasePoint.value } : {}),
            ...(lockedViewportId.value !== null
              ? { lockedViewportId: lockedViewportId.value }
              : {}),
          }
        : undefined,
    );
    const candidateBase: WorldCoords = freshHit ? { x: freshHit.x, y: freshHit.y } : rawWorld;
    if (
      lockedViewportId.value !== null &&
      !viewer.isPointInLockedViewportAtWorld(
        candidateBase.x,
        candidateBase.y,
        lockedViewportId.value,
      )
    ) {
      showMeasureNotice('已锁定当前视口，请在视口边界内继续拾取（Esc 取消）');
      return;
    }
    setSnapBase(
      candidateBase,
      draftSpace.value ??
        resolveUnlockedSpaceAtWorld(rawWorld, candidateBase, freshHit?.viewportId ?? null),
    );
    pointerWorld.value = rawWorld;
    refreshActiveSnap();
    redrawSnapOverlay();
    return;
  }

  if (markupActive.value) {
    if (
      canvasPointerDownPos &&
      (canvasPointerDownPos.button !== 0 ||
        Math.hypot(ev.clientX - canvasPointerDownPos.x, ev.clientY - canvasPointerDownPos.y) > 5)
    ) {
      return;
    }
    handleMarkupPickAtClick(ev);
    return;
  }

  // Pan-mode selection: clear any active measurement callout selection on empty canvas click,
  // and hit-test existing markups to expose blue Grips & MarkupSelectionCapsule.
  if (!measureActive.value && !twoPointCalActive.value && activeTool.value === 'pan') {
    if (
      canvasPointerDownPos &&
      (canvasPointerDownPos.button !== 0 ||
        Math.hypot(ev.clientX - canvasPointerDownPos.x, ev.clientY - canvasPointerDownPos.y) > 5)
    ) {
      return;
    }
    if (selectedMeasureId.value !== null || measureSelectionCapsuleActive.value) {
      selectedMeasureId.value = null;
      measureSelectionCapsuleActive.value = false;
    }
    if (markupsVisible.value) {
      const rect = canvas.getBoundingClientRect();
      const cam = viewer.getCamera();
      const rawW = cam.screenToWorld(ev.clientX - rect.left, ev.clientY - rect.top);
      const tolWorld = Math.max(1e-4, 9 / Math.max(1e-6, cam.scale));
      const hit = markupManager.hitTest(rawW.x, rawW.y, tolWorld, activeLayoutName.value, {
        isPointInViewport: isPointInViewportWcs,
        cameraScale: cam.scale,
        cameraRotationRad: cam.rotationRad,
      });
      if (hit) {
        selectedMarkupId.value = hit.annotationId;
        markupManager.select(hit.annotationId);
        markupVersion.value += 1;
      } else if (selectedMarkupId.value !== null) {
        selectedMarkupId.value = null;
        markupManager.select(null);
        markupVersion.value += 1;
      }
    }
    return;
  }

  if (!measureActive.value && !twoPointCalActive.value) return;
  if (
    canvasPointerDownPos &&
    (canvasPointerDownPos.button !== 0 ||
      Math.hypot(ev.clientX - canvasPointerDownPos.x, ev.clientY - canvasPointerDownPos.y) > 5)
  ) {
    return;
  }
  const rect = canvas.getBoundingClientRect();
  handleMeasurePickAtScreen(ev.clientX - rect.left, ev.clientY - rect.top, ev.detail >= 2);
}

function handleCanvasDoubleClick(ev: MouseEvent): void {
  flushPendingPointerTelemetrySync();
  lastCloudClickCloseState = null;
  if (ev.altKey && snapEnabled.value && !twoPointCalActive.value) {
    ev.preventDefault();
    return;
  }
  if (markupActive.value && hasMarkupDraft.value) {
    ev.preventDefault();
    if (
      markupKind.value === 'polyline' ||
      markupKind.value === 'polygon' ||
      markupKind.value === 'rev-cloud-poly'
    ) {
      commitMultiVertexMarkupDraft();
    }
    return;
  }
  if (!measureActive.value && !twoPointCalActive.value) return;
  ev.preventDefault();
  if (twoPointCalActive.value) return;
  if (measureMode.value === 'polyline' || measureMode.value === 'area') {
    commitMultiVertexMeasureDraft();
  }
}

function cacheRevisionDetail(detail: DrawingDetailDto): void {
  if (closedDocIds.has(detail.docId) || !detail.revId) return;
  let revMap = revisionsByDocId.get(detail.docId);
  if (!revMap) {
    revMap = new Map<string, DrawingDetailDto>();
    revisionsByDocId.set(detail.docId, revMap);
  }
  revMap.set(detail.revId, detail);
  revisionsCacheVersion.value += 1;
}

const activeDocRevisions = computed<RevisionSummaryDto[]>(() => {
  const doc = activeDrawing.value;
  if (!doc) return [];
  const listed = revisionSummariesByDocId.value[doc.docId];
  if (listed && listed.length > 0) return listed;
  if (doc.revId) {
    return [
      {
        revId: doc.revId,
        docId: doc.docId,
        revNo: doc.revNo ?? 1,
        sourceSha256: doc.sourceSha256 ?? '',
        sourceFormat: doc.sourceFormat ?? 'dxf',
        status: doc.status ?? 'ready',
        createdAtMs: doc.createdAtMs,
      },
    ];
  }
  return [];
});

async function refreshRevisionsForDoc(docId: string): Promise<RevisionSummaryDto[]> {
  if (!docId || client.isDisposed() || closedDocIds.has(docId)) return [];
  revisionListLoading.value = true;
  try {
    const list = await client.listRevisions(docId);
    if (!closedDocIds.has(docId)) {
      revisionSummariesByDocId.value = {
        ...revisionSummariesByDocId.value,
        [docId]: list,
      };
    }
    return list;
  } catch {
    return revisionSummariesByDocId.value[docId] ?? [];
  } finally {
    revisionListLoading.value = false;
  }
}

function triggerRevisionUpload(): void {
  if (!activeDrawing.value || !canUploadDrawing.value) return;
  revisionFileInputRef.value?.click();
}

async function handleRevisionFileChange(ev: Event): Promise<void> {
  const input = ev.target as HTMLInputElement;
  const files = input.files ? Array.from(input.files) : [];
  input.value = '';
  const targetDoc = activeDrawing.value;
  if (!targetDoc || files.length === 0 || !canUploadDrawing.value) return;
  await uploadRevisionForActiveDoc(targetDoc, files);
}

async function isUploadSessionAlive(expectedEpoch: number): Promise<boolean> {
  if (embedAuthTransitionPromise) {
    await embedAuthTransitionPromise;
  }
  return expectedEpoch === embedSessionEpoch && !componentUnmounted && !client.isDisposed();
}

async function uploadRevisionForActiveDoc(targetDoc: DrawingDetailDto, files: File[]): Promise<void> {
  const sessionEpoch = embedSessionEpoch;
  const { cadFiles, rasterFiles } = await partitionUploadFilesWithSniff(files);
  if (!(await isUploadSessionAlive(sessionEpoch))) return;
  if (cadFiles.length > 1) {
    errorMessage.value = '升版上传一次仅支持单个 DWG / DXF / DWS / DWT 图纸文件（可附带光栅配图）';
    return;
  }
  const cadFile = cadFiles[0];
  if (!cadFile) {
    errorMessage.value = '请选择有效的 DWG / DXF / DWS / DWT 图纸文件用于升版上传';
    return;
  }
  const imageChunks = chunkCompanionImageUploads(rasterFiles, undefined, {
    maxBatchBytes: MAX_MULTIPART_BODY_BUDGET_BYTES,
    firstBatchReservedBytes: cadFile.size,
  });
  const firstImageChunk = imageChunks[0];
  const extraImageChunks = imageChunks.slice(1);
  const prevLayoutNorm = activeLayoutName.value.normalize('NFC').trim();
  const reqId = ++loadRequestSeq;
  errorMessage.value = null;
  startLoadingForRequest(
    reqId,
    targetDoc.title ? `正在加载图纸：${targetDoc.title}` : DEFAULT_LOADING_TITLE,
  );
  activeView.value = 'workbench';
  try {
    // Preserve current revision in revisionsByDocId before advancing active tab
    cacheRevisionDetail(targetDoc);
    if (!(await isUploadSessionAlive(sessionEpoch))) return;
    let nextDetail = await client.uploadRevision(
      targetDoc.docId,
      cadFile,
      cadFile.name,
      firstImageChunk && firstImageChunk.length > 0 ? firstImageChunk : undefined,
    );
    if (
      sessionEpoch !== embedSessionEpoch ||
      componentUnmounted ||
      client.isDisposed() ||
      closedDocIds.has(targetDoc.docId)
    ) {
      return;
    }
    const committedRevId = nextDetail.revId ?? undefined;
    recordKnownFileSize(targetDoc.docId, (nextDetail as DrawingDetailWithSize).fileSizeBytes ?? cadFile.size);
    cacheRevisionDetail(nextDetail);
    void refreshRevisionsForDoc(targetDoc.docId);

    for (const chunk of extraImageChunks) {
      if (!(await isUploadSessionAlive(sessionEpoch)) || closedDocIds.has(targetDoc.docId)) {
        break;
      }
      try {
        nextDetail = await client.uploadCompanionImages(targetDoc.docId, chunk, committedRevId);
        if (sessionEpoch !== embedSessionEpoch || componentUnmounted || client.isDisposed()) {
          break;
        }
        await syncUpdatedCompanionDetail(nextDetail);
      } catch (err) {
        if (reqId === loadRequestSeq && sessionEpoch === embedSessionEpoch) {
          const reason = err instanceof Error ? err.message : String(err);
          errorMessage.value = `新版本已提交，但部分关联配图上传失败（${reason}），可通过「补传配图」重试`;
        }
        break;
      }
    }
    if (
      sessionEpoch !== embedSessionEpoch ||
      componentUnmounted ||
      client.isDisposed() ||
      closedDocIds.has(targetDoc.docId)
    ) {
      return;
    }

    const matchedLayout =
      nextDetail.layouts.find((l) => l.name.normalize('NFC').trim() === prevLayoutNorm) ??
      nextDetail.layouts.find((l) => !l.isPaper) ??
      nextDetail.layouts[0] ??
      null;
    if (matchedLayout && reqId === loadRequestSeq) {
      await activateDrawingLayout(nextDetail, matchedLayout, reqId, true);
    }
  } catch (err) {
    if (reqId === loadRequestSeq && sessionEpoch === embedSessionEpoch) {
      errorMessage.value = err instanceof Error ? err.message : String(err);
    }
  } finally {
    if (reqId === loadRequestSeq && sessionEpoch === embedSessionEpoch) {
      clearLoadingProgress();
    }
  }
}

async function handleSelectRevision(rev: RevisionSummaryDto): Promise<void> {
  const doc = activeDrawing.value;
  if (!doc || doc.docId !== rev.docId || client.isDisposed()) return;
  if (doc.revId === rev.revId) return;

  const prevLayoutNorm = activeLayoutName.value.normalize('NFC').trim();
  const cachedRevDetail = revisionsByDocId.get(doc.docId)?.get(rev.revId);
  const cachedMatchedLayout = cachedRevDetail
    ? (cachedRevDetail.layouts.find((l) => l.name.normalize('NFC').trim() === prevLayoutNorm) ??
      cachedRevDetail.layouts.find((l) => !l.isPaper) ??
      cachedRevDetail.layouts[0] ??
      null)
    : null;
  const cached = Boolean(
    cachedRevDetail &&
      cachedMatchedLayout &&
      isLayoutSceneCached(cachedRevDetail.docId, cachedMatchedLayout.layoutId),
  );
  const loadingTitle = rev.revNo
    ? `正在加载图纸：${doc.title} [v${rev.revNo}]`
    : doc.title
      ? `正在加载图纸：${doc.title}`
      : DEFAULT_LOADING_TITLE;
  const reqId = ++loadRequestSeq;
  errorMessage.value = null;
  if (!cached) {
    startLoadingForRequest(reqId, loadingTitle);
  } else if (isLoadingDrawing.value) {
    clearLoadingProgress();
  }
  try {
    cacheRevisionDetail(doc);
    let revDetail = cachedRevDetail;
    if (!revDetail) {
      revDetail = await client.getDrawing(doc.docId, rev.revId);
      cacheRevisionDetail(revDetail);
    }
    if (reqId !== loadRequestSeq || closedDocIds.has(doc.docId)) return;

    const matchedLayout =
      revDetail.layouts.find((l) => l.name.normalize('NFC').trim() === prevLayoutNorm) ??
      revDetail.layouts.find((l) => !l.isPaper) ??
      revDetail.layouts[0] ??
      null;
    if (matchedLayout) {
      await activateDrawingLayout(revDetail, matchedLayout, reqId, false, loadingTitle);
    }
  } catch (err) {
    if (reqId === loadRequestSeq) {
      errorMessage.value = err instanceof Error ? err.message : String(err);
    }
  } finally {
    if (reqId === loadRequestSeq) {
      clearLoadingProgress();
    }
  }
}

async function handleCompareWithPreviousRevision(prevRev: RevisionSummaryDto): Promise<void> {
  const currentDoc = activeDrawing.value;
  const currentLay = activeLayout.value;
  if (!currentDoc || !currentLay || currentDoc.docId !== prevRev.docId || client.isDisposed()) {
    return;
  }
  errorMessage.value = null;
  try {
    cacheRevisionDetail(currentDoc);
    let prevDetail = revisionsByDocId.get(currentDoc.docId)?.get(prevRev.revId);
    if (!prevDetail) {
      prevDetail = await client.getDrawing(currentDoc.docId, prevRev.revId);
      cacheRevisionDetail(prevDetail);
    }
    if (closedDocIds.has(currentDoc.docId)) return;
    const curLayoutNorm = currentLay.name.normalize('NFC').trim();
    const prevLayout =
      prevDetail.layouts.find((l) => l.name.normalize('NFC').trim() === curLayoutNorm) ??
      prevDetail.layouts.find((l) => !l.isPaper) ??
      prevDetail.layouts[0];
    if (!prevLayout) {
      errorMessage.value = '上一版本未包含可对比的布局';
      return;
    }
    const prevSceneKey = makeSceneKey(prevDetail.docId, prevLayout.layoutId);
    const curSceneKey = makeSceneKey(currentDoc.docId, currentLay.layoutId);

    exitMeasureModeForCompare();
    layerPanelOpen.value = false;
    measureLedgerOpen.value = false;
    bookmarkPanelOpen.value = false;
    markupListOpen.value = false;
    activeView.value = 'workbench';
    compareActiveTab.value = 'diff';
    comparePanelOpen.value = true;
    await applyDiffComparePair(prevSceneKey, curSceneKey, { fitUnion: true });
  } catch (err) {
    errorMessage.value = err instanceof Error ? err.message : String(err);
  }
}

function handleLayoutMetadataRefreshed(detail: DrawingDetailDto, layout: LayoutDto): void {
  if (closedDocIds.has(detail.docId)) return;
  cacheRevisionDetail(detail);
  const currentTab = drawings.value.find((d) => d.docId === detail.docId);
  if (
    !currentTab ||
    !currentTab.revId ||
    !detail.revId ||
    currentTab.revId === detail.revId
  ) {
    upsertDrawing(detail);
  }
  const sceneKey = makeSceneKey(detail.docId, layout.layoutId);
  evictSearchIndexKey(sceneKey);
  inFlightSearchLoads.delete(sceneKey);
  if (
    activeDocId.value === detail.docId &&
    activeLayoutId.value === layout.layoutId &&
    viewer &&
    !viewer.isDisposed()
  ) {
    const summary = viewer.getSceneSummary();
    if (summary) {
      sceneSummary.value = summary;
      syncLayoutPrimCount(detail.docId, layout.layoutId, summary);
    }
    layers.value = viewer.getLayers().map((l) => ({ ...l }));
    tileProgress.value = viewer.getTileProgress(sceneKey);
    syncCameraSnapshot();
    refreshActiveSnap();
    if (searchPanelOpen.value) {
      void ensureSearchIndexAndRun();
    }
  }
}

function thumbnailResultToDataUrl(result: ThumbnailBitmapResult): string | null {
  if (typeof document === 'undefined') {
    result.bitmap?.close();
    return null;
  }
  if (!thumbCanvas) {
    thumbCanvas = document.createElement('canvas');
  }
  thumbCanvas.width = Math.max(1, result.width);
  thumbCanvas.height = Math.max(1, result.height);
  const ctx = thumbCanvas.getContext('2d');
  if (!ctx) {
    result.bitmap?.close();
    return null;
  }
  ctx.clearRect(0, 0, thumbCanvas.width, thumbCanvas.height);
  if (result.bitmap) {
    ctx.drawImage(result.bitmap, 0, 0, thumbCanvas.width, thumbCanvas.height);
    result.bitmap.close();
  } else if (result.imageData && typeof ImageData !== 'undefined') {
    const imgData =
      result.imageData instanceof ImageData
        ? result.imageData
        : new ImageData(
            new Uint8ClampedArray(result.imageData.data),
            result.imageData.width,
            result.imageData.height,
          );
    ctx.putImageData(imgData, 0, 0);
  }
  try {
    return thumbCanvas.toDataURL('image/png');
  } catch {
    return null;
  }
}

function dataUrlToBlob(dataUrl: string): Blob | null {
  const match = dataUrl.match(/^data:([^;]+);base64,(.+)$/);
  if (!match) return null;
  try {
    const mime = match[1] ?? 'image/png';
    const binary = atob(match[2] ?? '');
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i += 1) {
      bytes[i] = binary.charCodeAt(i);
    }
    return new Blob([bytes], { type: mime });
  } catch {
    return null;
  }
}

async function thumbnailResultToPng(
  result: ThumbnailBitmapResult,
): Promise<{ dataUrl: string; blob: Blob } | null> {
  if (typeof document === 'undefined') {
    result.bitmap?.close();
    return null;
  }
  const offscreen = document.createElement('canvas');
  offscreen.width = Math.max(1, result.width || UPLOAD_THUMB_WIDTH);
  offscreen.height = Math.max(1, result.height || UPLOAD_THUMB_HEIGHT);
  const ctx = offscreen.getContext('2d');
  if (!ctx) {
    result.bitmap?.close();
    return null;
  }
  ctx.clearRect(0, 0, offscreen.width, offscreen.height);
  if (result.bitmap) {
    ctx.drawImage(result.bitmap, 0, 0, offscreen.width, offscreen.height);
    result.bitmap.close();
  } else if (result.imageData && typeof ImageData !== 'undefined') {
    const imgData =
      result.imageData instanceof ImageData
        ? result.imageData
        : new ImageData(
            new Uint8ClampedArray(result.imageData.data),
            result.imageData.width,
            result.imageData.height,
          );
    ctx.putImageData(imgData, 0, 0);
  } else {
    return null;
  }
  let dataUrl: string;
  try {
    dataUrl = offscreen.toDataURL('image/png');
  } catch {
    return null;
  }
  if (!dataUrl || !dataUrl.startsWith('data:image/')) {
    return null;
  }
  const blob = await new Promise<Blob | null>((resolve) => {
    if (typeof offscreen.toBlob !== 'function') {
      resolve(null);
      return;
    }
    try {
      offscreen.toBlob((out) => resolve(out), 'image/png');
    } catch {
      resolve(null);
    }
  });
  const resolvedBlob = blob ?? dataUrlToBlob(dataUrl);
  if (!resolvedBlob) return null;
  return { dataUrl, blob: resolvedBlob };
}

function enqueueOffscreenThumbRender<T>(task: () => Promise<T>): Promise<T> {
  const next = offscreenThumbChain.then(task, task);
  offscreenThumbChain = next.then(
    () => undefined,
    () => undefined,
  );
  return next;
}

function revokePersistedThumbnailUrl(url: string | undefined): void {
  if (url && persistedThumbnailObjectUrls.has(url)) {
    persistedThumbnailObjectUrls.delete(url);
    if (typeof URL !== 'undefined' && typeof URL.revokeObjectURL === 'function') {
      URL.revokeObjectURL(url);
    }
  }
}

function clearAllPersistedThumbnails(): void {
  for (const url of persistedThumbnailObjectUrls) {
    if (typeof URL !== 'undefined' && typeof URL.revokeObjectURL === 'function') {
      URL.revokeObjectURL(url);
    }
  }
  persistedThumbnailObjectUrls.clear();
  persistedThumbnailSourceUrlByDocId.clear();
  inFlightPersistedThumbnailUrls.clear();
  stagedUploadedThumbUrlByDocId.clear();
  persistedThumbnailsByDocId.value = {};
}

function seedPersistedThumbnail(
  docId: string,
  dataUrl: string,
  serverThumbUrl?: string | null,
): void {
  const prevUrl = persistedThumbnailsByDocId.value[docId];
  if (prevUrl && prevUrl !== dataUrl) {
    revokePersistedThumbnailUrl(prevUrl);
  }
  if (serverThumbUrl) {
    persistedThumbnailSourceUrlByDocId.set(docId, serverThumbUrl);
  }
  persistedThumbnailsByDocId.value = {
    ...persistedThumbnailsByDocId.value,
    [docId]: dataUrl,
  };
}

function syncPersistedLibraryThumbnails(
  summaries: readonly DrawingSummaryDto[],
  sessionEpoch: number,
): void {
  if (
    componentUnmounted ||
    client.isDisposed() ||
    typeof client.fetchDrawingThumbnailBlob !== 'function' ||
    typeof URL === 'undefined' ||
    typeof URL.createObjectURL !== 'function'
  ) {
    return;
  }

  const activeServerUrlByDoc = new Map<string, string | null>();
  for (const summary of summaries) {
    const rawUrl = summary.thumbnailUrl?.trim();
    activeServerUrlByDoc.set(summary.docId, rawUrl && rawUrl.length > 0 ? rawUrl : null);
  }

  // Revoke stale cloud Object URLs for drawings removed or cleared on server
  let pruned = false;
  const nextMap = { ...persistedThumbnailsByDocId.value };
  for (const [docId, sourceUrl] of Array.from(persistedThumbnailSourceUrlByDocId.entries())) {
    const latestUrl = activeServerUrlByDoc.get(docId);
    if (!latestUrl) {
      if (persistedThumbnailObjectUrls.has(nextMap[docId] ?? '')) {
        revokePersistedThumbnailUrl(nextMap[docId]);
        delete nextMap[docId];
        pruned = true;
      }
      persistedThumbnailSourceUrlByDocId.delete(docId);
    } else if (latestUrl !== sourceUrl) {
      // Updated thumbnail version will be fetched below
      persistedThumbnailSourceUrlByDocId.delete(docId);
    }
  }
  if (pruned) {
    persistedThumbnailsByDocId.value = nextMap;
  }

  for (const summary of summaries) {
    const thumbUrl = activeServerUrlByDoc.get(summary.docId);
    if (!thumbUrl) continue;
    if (
      persistedThumbnailSourceUrlByDocId.get(summary.docId) === thumbUrl &&
      persistedThumbnailsByDocId.value[summary.docId]
    ) {
      continue;
    }
    if (inFlightPersistedThumbnailUrls.get(summary.docId) === thumbUrl) {
      continue;
    }

    const docId = summary.docId;
    inFlightPersistedThumbnailUrls.set(docId, thumbUrl);
    void client
      .fetchDrawingThumbnailBlob(thumbUrl)
      .then((blob) => {
        if (
          componentUnmounted ||
          sessionEpoch !== embedSessionEpoch ||
          client.isDisposed() ||
          inFlightPersistedThumbnailUrls.get(docId) !== thumbUrl
        ) {
          return;
        }
        const objectUrl = URL.createObjectURL(blob);
        persistedThumbnailObjectUrls.add(objectUrl);
        const prevUrl = persistedThumbnailsByDocId.value[docId];
        if (prevUrl && prevUrl !== objectUrl) {
          revokePersistedThumbnailUrl(prevUrl);
        }
        persistedThumbnailSourceUrlByDocId.set(docId, thumbUrl);
        persistedThumbnailsByDocId.value = {
          ...persistedThumbnailsByDocId.value,
          [docId]: objectUrl,
        };
      })
      .catch(() => {
        // Leave placeholder cleanly if thumbnail fetch fails
      })
      .finally(() => {
        if (inFlightPersistedThumbnailUrls.get(docId) === thumbUrl) {
          inFlightPersistedThumbnailUrls.delete(docId);
        }
      });
  }
}

async function generateAndPersistDrawingThumbnail(
  detail: DrawingDetailDto,
  signal: AbortSignal,
  onProgress?: (percent: number) => void,
): Promise<string | null> {
  const sessionEpoch = uploadDialogSessionEpoch;
  if (
    signal.aborted ||
    componentUnmounted ||
    client.isDisposed() ||
    sessionEpoch !== embedSessionEpoch
  ) {
    return null;
  }
  const preferredLayout = pickPreferredThumbnailLayout(detail.layouts);
  if (!preferredLayout || !viewer || viewer.isDisposed()) {
    return null;
  }

  onProgress?.(15);
  const xcfBuffer = await client.fetchLayoutXcf(preferredLayout.xcfUrl, 20, signal);
  if (
    signal.aborted ||
    componentUnmounted ||
    client.isDisposed() ||
    sessionEpoch !== embedSessionEpoch ||
    !viewer ||
    viewer.isDisposed()
  ) {
    return null;
  }

  onProgress?.(45);
  const tempSceneKey = `__thumb_staging_${detail.docId}_${Date.now()}_${++offscreenThumbSeq}__`;
  const encoded = await enqueueOffscreenThumbRender(async () => {
    if (
      signal.aborted ||
      componentUnmounted ||
      client.isDisposed() ||
      sessionEpoch !== embedSessionEpoch ||
      !viewer ||
      viewer.isDisposed()
    ) {
      return null;
    }
    try {
      await viewer.loadSceneBuffer(tempSceneKey, xcfBuffer, {
        docId: detail.docId,
        ...(detail.revId ? { revId: detail.revId } : {}),
        layoutId: preferredLayout.layoutId,
        ...(preferredLayout.encoderVersion !== undefined
          ? { encoderVersion: preferredLayout.encoderVersion }
          : {}),
        ...(preferredLayout.etag ? { etag: preferredLayout.etag } : {}),
        ...(preferredLayout.layoutGeneration !== undefined
          ? { layoutGeneration: preferredLayout.layoutGeneration }
          : {}),
        ...(detail.rasterBindings ? { rasterBindings: detail.rasterBindings } : {}),
        client,
        activate: false,
      });
      if (typeof viewer.waitForSceneRasters === 'function') {
        await viewer.waitForSceneRasters(tempSceneKey, signal);
      }
      if (
        signal.aborted ||
        componentUnmounted ||
        client.isDisposed() ||
        sessionEpoch !== embedSessionEpoch ||
        !viewer ||
        viewer.isDisposed()
      ) {
        return null;
      }
      onProgress?.(70);
      const bitmapResult = await viewer.renderThumbnailToBitmap(
        UPLOAD_THUMB_WIDTH,
        UPLOAD_THUMB_HEIGHT,
        tempSceneKey,
      );
      if (signal.aborted) {
        bitmapResult.bitmap?.close();
        return null;
      }
      return await thumbnailResultToPng(bitmapResult);
    } catch (err) {
      if (signal.aborted || (err instanceof Error && err.name === 'AbortError')) {
        return null;
      }
      throw err;
    } finally {
      if (viewer && !viewer.isDisposed()) {
        viewer.closeScene(tempSceneKey);
      }
    }
  });

  if (
    signal.aborted ||
    componentUnmounted ||
    client.isDisposed() ||
    sessionEpoch !== embedSessionEpoch ||
    !encoded
  ) {
    return null;
  }

  onProgress?.(90);
  const deferServerPersist =
    uploadTargetDrawing.value !== null && uploadTargetDrawing.value.docId === detail.docId;
  if (deferServerPersist) {
    stagedRevisionThumbBlobByKey.set(makeDocRevKey(detail.docId, detail.revId), encoded.blob);
    onProgress?.(100);
    return encoded.dataUrl;
  }
  if (typeof client.uploadDrawingThumbnail === 'function') {
    const uploaded = await client.uploadDrawingThumbnail(detail.docId, encoded.blob, signal);
    if (!signal.aborted && uploaded?.thumbnailUrl) {
      stagedUploadedThumbUrlByDocId.set(detail.docId, uploaded.thumbnailUrl);
    }
  }
  onProgress?.(100);
  return encoded.dataUrl;
}

async function refreshSceneThumbnail(sceneKey: string): Promise<void> {
  if (!viewer || viewer.isDisposed() || !loadedSceneKeys.has(sceneKey)) return;
  try {
    const result = await viewer.renderThumbnailToBitmap(THUMB_WIDTH, THUMB_HEIGHT, sceneKey);
    const url = thumbnailResultToDataUrl(result);
    if (url) {
      thumbnailsBySceneKey.value = {
        ...thumbnailsBySceneKey.value,
        [sceneKey]: url,
      };
    }
  } catch {
    // Ignore thumbnail failures in headless or context-lost states.
  }
}

async function refreshDiagnostics(): Promise<void> {
  if (client.isDisposed()) return;
  try {
    wasmError.value = null;
    wasmHandshake.value = await client.getCoreHandshake();
    wasmReady.value = true;
  } catch (err) {
    wasmError.value = err instanceof Error ? err.message : String(err);
    wasmHandshake.value = 'error';
  }

  try {
    serverError.value = null;
    serverHealth.value = await client.checkServerHealth();
  } catch (err) {
    serverHealth.value = null;
    serverError.value = err instanceof Error ? err.message : String(err);
  }
}

function openDisplaySettings(): void {
  const next = !settingsOpen.value;
  settingsOpen.value = next;
  if (next && displaySettingsMode.value === 'full') {
    void refreshDiagnostics();
  }
}

watch(displaySettingsMode, (mode, prevMode) => {
  if (mode === 'full' && prevMode !== 'full' && settingsOpen.value) {
    void refreshDiagnostics();
  }
});

function triggerFileDialog(forCompare: unknown = false): void {
  if (!canUploadDrawing.value) return;
  pendingCompareFileOpen = forCompare === true;
  fileInputRef.value?.click();
}

function triggerCompanionUpload(docId: string): void {
  if (!canUploadDrawing.value) return;
  companionTargetDocId.value = docId;
  companionFileInputRef.value?.click();
}

async function handleFileInputChange(ev: Event): Promise<void> {
  const forCompare = pendingCompareFileOpen;
  pendingCompareFileOpen = false;
  const input = ev.target as HTMLInputElement;
  const files = input.files ? Array.from(input.files) : [];
  input.value = '';
  if (!canUploadDrawing.value || files.length === 0) return;
  await uploadFileBatch(files, { forCompare });
}

async function handleCompanionFileChange(ev: Event): Promise<void> {
  const input = ev.target as HTMLInputElement;
  const files = input.files ? Array.from(input.files) : [];
  input.value = '';
  const targetDocId = companionTargetDocId.value ?? activeDocId.value;
  companionTargetDocId.value = null;
  if (!canUploadDrawing.value || !targetDocId || files.length === 0) return;
  await uploadMissingImagesForDoc(targetDocId, files);
}

function handleDragEnter(): void {
  if (!canUploadDrawing.value || uploadDialogOpen.value) return;
  dragEnterDepth += 1;
  isDragOver.value = true;
}

function handleDragLeave(): void {
  if (!canUploadDrawing.value || uploadDialogOpen.value) return;
  dragEnterDepth = Math.max(0, dragEnterDepth - 1);
  if (dragEnterDepth === 0) {
    isDragOver.value = false;
  }
}

async function handleFileDrop(ev: DragEvent): Promise<void> {
  if (!canUploadDrawing.value || uploadDialogOpen.value) return;
  dragEnterDepth = 0;
  isDragOver.value = false;
  pendingCompareFileOpen = false;
  const files = ev.dataTransfer?.files ? Array.from(ev.dataTransfer.files) : [];
  if (files.length === 0) return;
  if (activeView.value === 'library') {
    pendingUploadDialogFiles.value = files;
    handleOpenUploadDialog();
    return;
  }
  await uploadFileBatch(files, { forCompare: false });
}

function resetSearchForSceneChange(): void {
  searchRequestSeq += 1;
  lastCompletedSearchKey = '';
  searchResults.value = [];
  activeSearchIndex.value = -1;
  searchIndexError.value = null;
  activeSnapResult.value = null;
  setSnapBase(null);
  clearMeasureDraft();
  clearTwoPointCalState();
  clearTwoPointPendingState();
  measureScaleDrawerOpen.value = false;
  calibrationTargetSpace.value = null;
  hoverMeasureSpace.value = null;
  selectedMeasureId.value = null;
  measureSelectionCapsuleActive.value = false;
  redrawSearchOverlay();
  redrawSnapOverlay();
  redrawRegistrationOverlay();
  cameraVersion.value += 1;
}

function syncLayoutPrimCount(docId: string, layoutId: string, summary: ViewerSceneSummary): void {
  const basePrims = summary.counts.lines + summary.counts.tris + summary.counts.texts;
  const tilePrims = summary.tiles?.reduce((acc, t) => acc + Math.max(0, t.primCount), 0) ?? 0;
  const computedPrims = basePrims + tilePrims;
  if (computedPrims <= 0) return;
  const doc = drawings.value.find((d) => d.docId === docId);
  const lay = doc?.layouts.find((l) => l.layoutId === layoutId);
  if (lay && computedPrims > lay.primCount) {
    lay.primCount = computedPrims;
  }
}

function resolveLatestRevisionSnapshot(doc: DrawingDetailDto): DrawingDetailDto {
  if (!doc.revId) return doc;
  const cached = revisionsByDocId.get(doc.docId)?.get(doc.revId);
  if (!cached) return doc;
  return {
    ...doc,
    ...(cached.rasterBindings ? { rasterBindings: cached.rasterBindings } : {}),
    ...(cached.missingImages ? { missingImages: cached.missingImages } : {}),
  };
}

/**
 * Fetches or hot-switches a layout XCF stream behind a monotonic request token.
 * Commits `activeDocId`, `activeLayoutId`, `sceneSummary`, and `layers` atomically
 * ONLY if this request is still the latest and succeeds cleanly.
 */
async function activateDrawingLayout(
  doc: DrawingDetailDto,
  layout: LayoutDto,
  reqId: number,
  forceReload = false,
  loadingTitle?: string,
): Promise<boolean> {
  const sceneKey = makeSceneKey(doc.docId, layout.layoutId);
  const isDocStillOpen = () =>
    !closedDocIds.has(doc.docId) && drawings.value.some((d) => d.docId === doc.docId);

  if (!isDocStillOpen()) return false;

  if (!forceReload && viewer && !viewer.isDisposed() && loadedSceneKeys.has(sceneKey)) {
    if (reqId === loadRequestSeq && isDocStillOpen()) {
      syncViewRotationForDoc(doc.docId);
    }
    const cached = viewer.switchScene(sceneKey);
    if (cached && reqId === loadRequestSeq && isDocStillOpen()) {
      const committedDoc = resolveLatestRevisionSnapshot(doc);
      upsertDrawing(committedDoc);
      activeDocId.value = committedDoc.docId;
      activeLayoutId.value = layout.layoutId;
      docLastLayoutMap.set(committedDoc.docId, layout.layoutId);
      sceneSummary.value = cached;
      layers.value = cached.layers.map((l) => ({ ...l }));
      sceneExtents.value = normalizeExtentsFromSummary(cached);
      tileProgress.value = viewer.getTileProgress(sceneKey);
      syncLayoutPrimCount(committedDoc.docId, layout.layoutId, cached);
      resetSearchForSceneChange();
      syncCameraSnapshot();
      if (committedDoc.rasterBindings && Object.keys(committedDoc.rasterBindings).length > 0) {
        void viewer.updateRasterBindings(committedDoc.rasterBindings, sceneKey, client);
      }
      if (!thumbnailsBySceneKey.value[sceneKey]) {
        void refreshSceneThumbnail(sceneKey);
      }
      if (searchPanelOpen.value) {
        void ensureSearchIndexAndRun();
      }
      return true;
    }
  }

  const resolvedTitle =
    loadingTitle ?? (doc.title ? `正在加载图纸：${doc.title}` : DEFAULT_LOADING_TITLE);
  let acquiredLoading = false;
  if (reqId === loadRequestSeq) {
    if (!isLoadingDrawing.value) {
      startLoadingForRequest(reqId, resolvedTitle);
      acquiredLoading = true;
    } else {
      loadingOwnerReqId = reqId;
      loadingStageTitle.value = resolvedTitle;
    }
  }

  try {
    const onDownloadProgress = (loadedBytes: number, totalBytes: number | null): void => {
      if (reqId !== loadRequestSeq || !isDocStillOpen()) return;
      loadingStageCaption.value = STREAMING_LOADING_STAGE_CAPTION;
      loadingTelemetryText.value = formatLoadingTransferMb(loadedBytes, totalBytes);
      if (totalBytes !== null && Number.isFinite(totalBytes) && totalBytes > 0) {
        const ratio = Math.max(0, Math.min(1, loadedBytes / totalBytes));
        loadingProgressPct.value = Math.round(15 + ratio * 70);
      } else {
        loadingProgressPct.value = null;
      }
    };

    const xcfBuffer = await client.fetchLayoutXcf(
      layout.xcfUrl,
      20,
      undefined,
      onDownloadProgress,
    );
    if (reqId !== loadRequestSeq || !isDocStillOpen()) return false;

    if (viewer && !viewer.isDisposed()) {
      loadingProgressPct.value = 92;
      loadingStageCaption.value = DECODE_LOADING_STAGE_CAPTION;
      if (layout.primCount > 0) {
        loadingTelemetryText.value = `${layout.primCount.toLocaleString('en-US')} 图元`;
      } else if (loadingTelemetryText.value === DEFAULT_LOADING_TELEMETRY) {
        loadingTelemetryText.value = '';
      }
      const loadDoc = resolveLatestRevisionSnapshot(doc);
      const summary = await viewer.loadSceneBuffer(sceneKey, xcfBuffer, {
        docId: loadDoc.docId,
        ...(loadDoc.revId ? { revId: loadDoc.revId } : {}),
        layoutId: layout.layoutId,
        ...(layout.encoderVersion !== undefined ? { encoderVersion: layout.encoderVersion } : {}),
        ...(layout.etag ? { etag: layout.etag } : {}),
        ...(layout.layoutGeneration !== undefined
          ? { layoutGeneration: layout.layoutGeneration }
          : {}),
        ...(loadDoc.rasterBindings ? { rasterBindings: loadDoc.rasterBindings } : {}),
        client,
        activate: false,
      });
      if (!isDocStillOpen()) {
        viewer.closeScene(sceneKey);
        return false;
      }
      loadedSceneKeys.add(sceneKey);
      const normalizedExtents = normalizeExtentsFromSummary(summary);
      sceneExtentsByKey.set(sceneKey, normalizedExtents);
      if (reqId !== loadRequestSeq) {
        return false;
      }
      const prevRotationRad = viewer.getViewRotationRad();
      syncViewRotationForDoc(doc.docId);
      viewer.switchScene(sceneKey);
      if (Math.abs(prevRotationRad - viewer.getViewRotationRad()) > 1e-9) {
        viewer.fitExtents();
      }
      completedThumbnailScenes.delete(sceneKey);
      evictSearchIndexKey(sceneKey);
      const committedDoc = resolveLatestRevisionSnapshot(doc);
      upsertDrawing(committedDoc);
      activeDocId.value = committedDoc.docId;
      activeLayoutId.value = layout.layoutId;
      docLastLayoutMap.set(committedDoc.docId, layout.layoutId);
      sceneSummary.value = summary;
      layers.value = summary.layers.map((l) => ({ ...l }));
      sceneExtents.value = normalizedExtents;
      tileProgress.value = viewer.getTileProgress(sceneKey);
      syncLayoutPrimCount(committedDoc.docId, layout.layoutId, summary);
      resetSearchForSceneChange();
      syncCameraSnapshot();
      if (
        committedDoc.rasterBindings &&
        committedDoc.rasterBindings !== loadDoc.rasterBindings &&
        Object.keys(committedDoc.rasterBindings).length > 0
      ) {
        void viewer.updateRasterBindings(committedDoc.rasterBindings, sceneKey, client);
      }
      void refreshSceneThumbnail(sceneKey);
      if (searchPanelOpen.value) {
        void ensureSearchIndexAndRun();
      }
      return true;
    }

    // Headless / no-WebGL2 fallback: still commit selection atomically after fetch succeeds.
    if (reqId !== loadRequestSeq || !isDocStillOpen()) return false;
    const committedDoc = resolveLatestRevisionSnapshot(doc);
    upsertDrawing(committedDoc);
    activeDocId.value = committedDoc.docId;
    activeLayoutId.value = layout.layoutId;
    docLastLayoutMap.set(doc.docId, layout.layoutId);
    syncViewRotationForDoc(committedDoc.docId);
    resetSearchForSceneChange();
    if (searchPanelOpen.value) {
      void ensureSearchIndexAndRun();
    }
    return true;
  } finally {
    if (acquiredLoading && reqId === loadRequestSeq) {
      clearLoadingProgress(reqId);
    }
  }
}

function upsertDrawing(detail: DrawingDetailDto): void {
  if (closedDocIds.has(detail.docId)) return;
  cacheRevisionDetail(detail);
  const existingIdx = drawings.value.findIndex((d) => d.docId === detail.docId);
  if (existingIdx >= 0) {
    drawings.value.splice(existingIdx, 1, detail);
  } else {
    drawings.value.unshift(detail);
  }
}

async function uploadFileBatch(
  files: File[],
  options?: { forCompare?: boolean },
): Promise<void> {
  const sessionEpoch = embedSessionEpoch;
  const forCompare = options?.forCompare === true;
  const compareIntentAtStart = compareUploadIntentSeq;
  const originView = activeView.value;
  const originDocId = activeDocId.value;
  const { cadFiles, rasterFiles } = await partitionUploadFilesWithSniff(files);
  if (sessionEpoch !== embedSessionEpoch || componentUnmounted || client.isDisposed()) return;

  // Dropping only raster images while a drawing is active in workbench triggers Stage-2 companion binding!
  if (cadFiles.length === 0 && rasterFiles.length > 0) {
    if (
      originView === 'workbench' &&
      activeView.value === 'workbench' &&
      originDocId &&
      activeDocId.value === originDocId
    ) {
      await uploadMissingImagesForDoc(originDocId, rasterFiles);
    } else {
      errorMessage.value = '关联光栅图片需在审阅台打开目标图纸后再补传，或请选择 DWG、DXF、DWS、DWT 图纸文件';
    }
    return;
  }
  if (cadFiles.length === 0) return;

  const reqId = ++loadRequestSeq;
  errorMessage.value = null;
  startLoadingForRequest(reqId, DEFAULT_LOADING_TITLE);

  const errors: string[] = [];
  let lastDetail: DrawingDetailDto | null = null;

  try {
    for (const cadFile of cadFiles) {
      if (!(await isUploadSessionAlive(sessionEpoch))) break;
      const imageChunks = chunkCompanionImageUploads(rasterFiles, undefined, {
        maxBatchBytes: MAX_MULTIPART_BODY_BUDGET_BYTES,
        firstBatchReservedBytes: cadFile.size,
      });
      const firstImageChunk = imageChunks[0];
      const extraImageChunks = imageChunks.slice(1);
      try {
        let detail = await client.uploadDrawingWithAssets(
          cadFile,
          cadFile.name,
          firstImageChunk && firstImageChunk.length > 0 ? firstImageChunk : undefined,
        );
        if (sessionEpoch !== embedSessionEpoch || componentUnmounted || client.isDisposed()) break;
        const createdRevId = detail.revId ?? undefined;
        recordKnownFileSize(detail.docId, (detail as DrawingDetailWithSize).fileSizeBytes ?? cadFile.size);
        closedDocIds.delete(detail.docId);
        if (!closedDocIds.has(detail.docId)) {
          upsertDrawing(detail);
          lastDetail = detail;
        }
        // Upload any companion rasters beyond count or 240 MiB body budget in follow-up chunks.
        for (const chunk of extraImageChunks) {
          if (!(await isUploadSessionAlive(sessionEpoch)) || closedDocIds.has(detail.docId)) {
            break;
          }
          detail = await client.uploadCompanionImages(detail.docId, chunk, createdRevId);
          if (sessionEpoch !== embedSessionEpoch || componentUnmounted || client.isDisposed()) {
            break;
          }
          if (!closedDocIds.has(detail.docId)) {
            await syncUpdatedCompanionDetail(detail);
            const currentTab = drawings.value.find((d) => d.docId === detail.docId);
            if (!currentTab?.revId || !detail.revId || currentTab.revId === detail.revId) {
              lastDetail = detail;
            }
          }
        }
      } catch (err) {
        if (sessionEpoch === embedSessionEpoch) {
          errors.push(err instanceof Error ? err.message : String(err));
        }
      }
    }

    if (
      sessionEpoch === embedSessionEpoch &&
      lastDetail &&
      reqId === loadRequestSeq &&
      !closedDocIds.has(lastDetail.docId)
    ) {
      activeView.value = 'workbench';
      const initialLayout =
        lastDetail.layouts.find((l) => !l.isPaper) ?? lastDetail.layouts[0] ?? null;
      if (initialLayout) {
        try {
          const activated = await activateDrawingLayout(lastDetail, initialLayout, reqId, true);
          if (
            activated &&
            forCompare &&
            compareIntentAtStart === compareUploadIntentSeq &&
            reqId === loadRequestSeq &&
            sessionEpoch === embedSessionEpoch
          ) {
            comparePanelOpen.value = true;
            const newSceneKey = makeSceneKey(lastDetail.docId, initialLayout.layoutId);
            if (compareActiveTab.value === 'diff') {
              if (diffBaseSceneKey.value && diffBaseSceneKey.value !== newSceneKey) {
                diffTargetSceneKey.value = newSceneKey;
                void applyDiffComparePair(diffBaseSceneKey.value, newSceneKey, { fitUnion: true });
              } else {
                ensureDefaultCompareSelections();
              }
            } else if (compareActiveTab.value === 'overlay') {
              if (
                overlaySheets.value.length < MAX_OVERLAY_SHEETS &&
                !overlaySheets.value.some((s) => s.sceneKey === newSceneKey)
              ) {
                handleAddOverlaySheet(newSceneKey);
              }
            }
          }
        } catch (err) {
          errors.push(err instanceof Error ? err.message : String(err));
        }
      } else if (reqId === loadRequestSeq) {
        activeDocId.value = lastDetail.docId;
        activeLayoutId.value = null;
        syncViewRotationForDoc(lastDetail.docId);
      }
    }
    pendingCompareFileOpen = false;

    if (errors.length > 0 && reqId === loadRequestSeq) {
      errorMessage.value = errors.join('；');
    }
  } finally {
    if (reqId === loadRequestSeq) {
      clearLoadingProgress();
    }
  }
}

async function uploadMissingImagesForDoc(docId: string, files: File[]): Promise<void> {
  const chunks = chunkCompanionImageUploads(files, undefined, {
    maxBatchBytes: MAX_MULTIPART_BODY_BUDGET_BYTES,
  });
  if (chunks.length === 0) return;
  const sessionEpoch = embedSessionEpoch;
  const initialTab = drawings.value.find((d) => d.docId === docId);
  const targetRevId = initialTab?.revId ?? undefined;
  errorMessage.value = null;
  try {
    for (const chunk of chunks) {
      if (
        !(await isUploadSessionAlive(sessionEpoch)) ||
        closedDocIds.has(docId) ||
        !drawings.value.some((d) => d.docId === docId)
      ) {
        return;
      }
      const updated = await client.uploadCompanionImages(docId, chunk, targetRevId);
      if (
        sessionEpoch !== embedSessionEpoch ||
        componentUnmounted ||
        client.isDisposed() ||
        closedDocIds.has(docId) ||
        !drawings.value.some((d) => d.docId === docId)
      ) {
        return;
      }
      await syncUpdatedCompanionDetail(updated);
    }
  } catch (err) {
    if (sessionEpoch === embedSessionEpoch) {
      errorMessage.value = err instanceof Error ? err.message : String(err);
    }
  }
}

async function selectDrawing(
  doc: DrawingDetailDto,
  options?: { preserveView?: boolean; requestSeq?: number },
): Promise<void> {
  if (options?.requestSeq !== undefined && options.requestSeq !== loadRequestSeq) {
    return;
  }
  if (doc.docId === activeDocId.value && (options?.preserveView || activeView.value === 'workbench')) {
    if (options?.requestSeq === undefined) {
      loadRequestSeq += 1;
    }
    clearLoadingProgress();
    if (viewer && !viewer.isDisposed() && activeSceneKey.value && loadedSceneKeys.has(activeSceneKey.value)) {
      viewer.switchScene(activeSceneKey.value);
    }
    return;
  }
  const preferredLayoutId = docLastLayoutMap.get(doc.docId);
  const targetLayout =
    doc.layouts.find((l) => l.layoutId === preferredLayoutId) ??
    doc.layouts.find((l) => !l.isPaper) ??
    doc.layouts[0] ??
    null;
  if (!targetLayout) return;

  const loadingTitle = doc.title ? `正在加载图纸：${doc.title}` : DEFAULT_LOADING_TITLE;
  const cached = isLayoutSceneCached(doc.docId, targetLayout.layoutId);
  const reqId = options?.requestSeq ?? ++loadRequestSeq;
  errorMessage.value = null;
  if (!cached) {
    startLoadingForRequest(reqId, loadingTitle);
  } else if (isLoadingDrawing.value) {
    clearLoadingProgress();
  }
  if (!options?.preserveView) {
    activeView.value = 'workbench';
  }
  try {
    await activateDrawingLayout(doc, targetLayout, reqId, false, loadingTitle);
  } catch (err) {
    if (reqId === loadRequestSeq) {
      if (isUnauthorizedHttpError(err) && handleStandaloneBearerUnauthorized()) {
        return;
      }
      errorMessage.value = err instanceof Error ? err.message : String(err);
    }
  } finally {
    if (reqId === loadRequestSeq) {
      clearLoadingProgress();
    }
  }
}

async function closeDrawing(docId: string): Promise<void> {
  cancelPointerTelemetryRaf();
  isCanvasPanning.value = false;
  const idx = drawings.value.findIndex((d) => d.docId === docId);
  if (idx < 0) return;
  closedDocIds.add(docId);
  const closingDoc = drawings.value[idx]!;
  drawings.value.splice(idx, 1);
  docLastLayoutMap.delete(docId);
  docViewRotationDegMap.delete(docId);

  const nextThumbs = { ...thumbnailsBySceneKey.value };
  const closedKeys = new Set<string>();
  const overlayBaseBeforeClose = overlaySheets.value[0]?.sceneKey ?? '';
  const allDocRevisions: DrawingDetailDto[] = [closingDoc];
  const cachedRevs = revisionsByDocId.get(docId);
  if (cachedRevs) {
    for (const revDoc of cachedRevs.values()) {
      if (revDoc !== closingDoc) allDocRevisions.push(revDoc);
    }
    revisionsByDocId.delete(docId);
    revisionsCacheVersion.value += 1;
  }
  if (revisionSummariesByDocId.value[docId]) {
    const nextRevSummaries = { ...revisionSummariesByDocId.value };
    delete nextRevSummaries[docId];
    revisionSummariesByDocId.value = nextRevSummaries;
  }
  // Invalidate any in-flight annotation count fetch for this doc without resetting monotonic seqs.
  annotationCountLatestSeqByDocId.set(docId, ++annotationCountGlobalSeq);
  annotationCountPendingByDocId.delete(docId);
  annotationCountQueuedSet.delete(docId);
  if (docId in annotationCountByDocId.value) {
    const nextCounts = { ...annotationCountByDocId.value };
    delete nextCounts[docId];
    annotationCountByDocId.value = nextCounts;
  }
  snapshotBlobCache.revokeDoc(docId);
  if (drawings.value.length === 0) {
    resetMarkupFilters();
  }
  if (Object.keys(markupReplyDrafts.value).length > 0) {
    if (drawings.value.length === 0) {
      markupReplyDrafts.value = {};
      markupReplyDraftDocById.clear();
    } else {
      const nextDrafts = { ...markupReplyDrafts.value };
      let changed = false;
      for (const [annId, ownerDocId] of Array.from(markupReplyDraftDocById.entries())) {
        if (ownerDocId === docId) {
          markupReplyDraftDocById.delete(annId);
          if (annId in nextDrafts) {
            delete nextDrafts[annId];
            changed = true;
          }
        }
      }
      for (const item of markupManager.list()) {
        if (item.docId === docId && item.annotationId in nextDrafts) {
          delete nextDrafts[item.annotationId];
          markupReplyDraftDocById.delete(item.annotationId);
          changed = true;
        }
      }
      if (changed) {
        markupReplyDrafts.value = nextDrafts;
      }
    }
  }

  for (const revDoc of allDocRevisions) {
    for (const lay of revDoc.layouts) {
      const key = makeSceneKey(docId, lay.layoutId);
      if (closedKeys.has(key)) continue;
      closedKeys.add(key);
      if (loadedSceneKeys.has(key)) {
        viewer?.closeScene(key);
        loadedSceneKeys.delete(key);
      }
      sceneExtentsByKey.delete(key);
      fallbackSearchBridge?.evictScene(key);
      evictSearchIndexKey(key);
      inFlightSearchLoads.delete(key);
      completedThumbnailScenes.delete(key);
      measureStore.disposeSession(key);
      delete nextThumbs[key];
    }
  }
  measureStore.disposeDocument(docId);
  measureVersion.value += 1;
  markupManager.clearDocScopes(docId);
  const docEpochPrefix = `${docId}\u0000`;
  const docChains: Promise<void>[] = [];
  const closingAnnRoots = new Set<string>();
  const closingBmRoots = new Set<string>();
  for (const [key, barrier] of clearBarrierByLayout.entries()) {
    if (key.startsWith(docEpochPrefix)) docChains.push(barrier);
  }
  for (const [root, ownerDoc] of annotationChainDocId.entries()) {
    if (ownerDoc === docId) {
      closingAnnRoots.add(root);
      const chain = annotationMutationChains.get(root);
      if (chain) docChains.push(chain);
    }
  }
  for (const [root, ownerDoc] of bookmarkChainDocId.entries()) {
    if (ownerDoc === docId) {
      closingBmRoots.add(root);
      const chain = bookmarkMutationChains.get(root);
      if (chain) docChains.push(chain);
    }
  }
  const evictClosedDocMarkupMaps = () => {
    if (closedDocIds.has(docId)) {
      for (const key of Array.from(clearEpochByLayout.keys())) {
        if (key.startsWith(docEpochPrefix)) clearEpochByLayout.delete(key);
      }
      for (const key of Array.from(pendingLocalClearEchoCountByLayout.keys())) {
        if (key.startsWith(docEpochPrefix)) pendingLocalClearEchoCountByLayout.delete(key);
      }
    }
    if (closingAnnRoots.size > 0) {
      for (const root of closingAnnRoots) {
        annotationChainDocId.delete(root);
        annotationChainLayoutKey.delete(root);
        annotationChainEpoch.delete(root);
        annotationFaultedChains.delete(root);
      }
      for (const [id, root] of Array.from(annotationChainRootById.entries())) {
        if (!closingAnnRoots.has(root)) continue;
        annotationChainRootById.delete(id);
        annotationServerIdByLocal.delete(id);
        annotationLastLocalAckedRev.delete(id);
        stashedRemoteDuringDrag.delete(id);
      }
    }
    if (closingBmRoots.size > 0) {
      for (const root of closingBmRoots) {
        bookmarkChainDocId.delete(root);
      }
      for (const [id, root] of Array.from(bookmarkChainRootById.entries())) {
        if (!closingBmRoots.has(root)) continue;
        bookmarkChainRootById.delete(id);
        bookmarkServerIdByLocal.delete(id);
      }
    }
  };
  if (docChains.length > 0) {
    void Promise.allSettled(docChains).then(evictClosedDocMarkupMaps);
  } else {
    evictClosedDocMarkupMaps();
  }
  thumbnailsBySceneKey.value = nextThumbs;

  if (
    registrationWizard.value?.active &&
    (closedKeys.has(registrationWizard.value.targetSceneKey) ||
      closedKeys.has(getActiveRegistrationBaseSceneKey()))
  ) {
    cancelRegistrationWizard();
  }
  const overlayBaseClosed = Boolean(overlayBaseBeforeClose && closedKeys.has(overlayBaseBeforeClose));
  if (overlaySheets.value.some((s) => closedKeys.has(s.sceneKey))) {
    const surviving = overlaySheets.value.filter((s) => !closedKeys.has(s.sceneKey));
    overlaySheets.value = overlayBaseClosed ? rebaseOverlayEntriesOnBaseRemoved(surviving) : surviving;
  }
  if (overlayBaseClosed && compareMode.value === 'overlay' && viewer && !viewer.isDisposed()) {
    const accepted = viewer.getCompareOverlayState().overlay?.sheets ?? [];
    if (accepted.length > 0) {
      let unionExt = sceneExtentsByKey.get(accepted[0]!.sceneKey) ?? null;
      for (let i = 1; i < accepted.length; i += 1) {
        const ext = sceneExtentsByKey.get(accepted[i]!.sceneKey);
        if (unionExt && ext) {
          unionExt = computeUnionExtentsWcs(unionExt, ext, accepted[i]!.alignment);
        } else if (ext) {
          unionExt = ext;
        }
      }
      if (unionExt) {
        await viewer.flyToBbox(unionExt, { durationMs: 0, padding: 1.15 });
        syncCameraSnapshot();
      }
    }
  }
  if (closedKeys.has(diffBaseSceneKey.value) || closedKeys.has(diffTargetSceneKey.value)) {
    manualDiffPairKey = null;
    if (closedKeys.has(diffBaseSceneKey.value)) diffBaseSceneKey.value = '';
    if (closedKeys.has(diffTargetSceneKey.value)) diffTargetSceneKey.value = '';
    ensureDefaultCompareSelections();
  }

  if (activeDocId.value !== docId) return;

  const nextDoc = drawings.value[idx] ?? drawings.value[idx - 1] ?? null;
  if (!nextDoc) {
    const prevSeq = loadRequestSeq;
    loadRequestSeq += 1;
    if (loadingOwnerReqId === prevSeq) {
      clearLoadingProgress(prevSeq);
    }
    activeDocId.value = null;
    activeLayoutId.value = null;
    syncViewRotationForDoc(null);
    sceneSummary.value = null;
    layers.value = [];
    sceneExtents.value = null;
    cameraViewBounds.value = null;
    tileProgress.value = null;
    resetSearchForSceneChange();
    if (contextMenu.value.open) {
      closeContextMenu();
    }
    snapPopoverOpen.value = false;
    if (measureActive.value || measureLedgerOpen.value) {
      exitMeasureMode();
    }
    if (markupActive.value || markupListOpen.value) {
      exitMarkupMode();
    }
    if (compareMode.value !== 'none' || comparePanelOpen.value || registrationWizard.value?.active) {
      handleExitCompareOverlay();
    }
    activeWorkbenchPanel.value = null;
    activeLeftOverlay.value = null;
    activeTool.value = 'pan';
    if (viewer && !viewer.isDisposed()) {
      viewer.setTool('pan');
    }
    return;
  }

  await selectDrawing(nextDoc, { preserveView: activeView.value === 'library' });
}

async function loadLayout(layout: LayoutDto, rethrow = false): Promise<void> {
  const doc = activeDrawing.value;
  if (!doc) return;
  if (layout.layoutId === activeLayoutId.value) {
    if (inFlightLayoutSwitchReqId !== null && inFlightLayoutSwitchReqId === loadRequestSeq) {
      loadRequestSeq += 1;
      inFlightLayoutSwitchReqId = null;
      clearLoadingProgress();
    }
    return;
  }

  const loadingTitle = `正在切换布局：${layout.name}`;
  const cached = isLayoutSceneCached(doc.docId, layout.layoutId);
  const reqId = ++loadRequestSeq;
  inFlightLayoutSwitchReqId = reqId;
  errorMessage.value = null;
  if (!cached) {
    startLoadingForRequest(reqId, loadingTitle);
  } else if (isLoadingDrawing.value) {
    clearLoadingProgress();
  }
  try {
    await activateDrawingLayout(doc, layout, reqId, false, loadingTitle);
  } catch (err) {
    if (reqId === loadRequestSeq) {
      if (isUnauthorizedHttpError(err) && handleStandaloneBearerUnauthorized()) {
        return;
      }
      errorMessage.value = err instanceof Error ? err.message : String(err);
    }
    if (rethrow) throw err;
  } finally {
    if (inFlightLayoutSwitchReqId === reqId) {
      inFlightLayoutSwitchReqId = null;
    }
    if (reqId === loadRequestSeq) {
      clearLoadingProgress();
    }
  }
}

function getLibraryDocThumbnail(doc: DrawingDetailDto): string | null {
  const preferredLayoutId = docLastLayoutMap.get(doc.docId);
  if (preferredLayoutId) {
    const preferredThumb = thumbnailsBySceneKey.value[makeSceneKey(doc.docId, preferredLayoutId)];
    if (preferredThumb) return preferredThumb;
  }
  for (const lay of doc.layouts) {
    const thumb = thumbnailsBySceneKey.value[makeSceneKey(doc.docId, lay.layoutId)];
    if (thumb) return thumb;
  }
  return null;
}

async function syncUpdatedCompanionDetail(updated: DrawingDetailDto): Promise<void> {
  if (closedDocIds.has(updated.docId)) return;
  cacheRevisionDetail(updated);
  const currentTab = drawings.value.find((d) => d.docId === updated.docId);
  if (!currentTab || !currentTab.revId || !updated.revId || currentTab.revId === updated.revId) {
    upsertDrawing(updated);
  }
  if (viewer && !viewer.isDisposed() && updated.rasterBindings) {
    for (const lay of updated.layouts) {
      const key = makeSceneKey(updated.docId, lay.layoutId);
      if (loadedSceneKeys.has(key)) {
        await viewer.updateRasterBindings(updated.rasterBindings, key, client);
        void refreshSceneThumbnail(key);
      }
    }
  }
}

async function runSingleAnnotationCountFetch(docId: string): Promise<void> {
  if (
    !docId ||
    componentUnmounted ||
    client.isDisposed() ||
    closedDocIds.has(docId) ||
    !drawings.value.some((d) => d.docId === docId)
  ) {
    return;
  }
  const sessionEpoch = embedSessionEpoch;
  const reqSeq = ++annotationCountGlobalSeq;
  annotationCountLatestSeqByDocId.set(docId, reqSeq);
  annotationCountActiveSeqByDocId.set(docId, reqSeq);
  try {
    const allAnnotations = await client.listAnnotations(docId);
    if (
      componentUnmounted ||
      sessionEpoch !== embedSessionEpoch ||
      annotationCountLatestSeqByDocId.get(docId) !== reqSeq ||
      closedDocIds.has(docId) ||
      !drawings.value.some((d) => d.docId === docId) ||
      !Array.isArray(allAnnotations)
    ) {
      return;
    }
    const count = allAnnotations.length;
    if (annotationCountByDocId.value[docId] !== count) {
      annotationCountByDocId.value = {
        ...annotationCountByDocId.value,
        [docId]: count,
      };
    }
  } catch {
    // Keep prior cached document-wide count (or null) on fetch error — never fabricate 0.
  } finally {
    const wasActiveOwner = annotationCountActiveSeqByDocId.get(docId) === reqSeq;
    if (wasActiveOwner) {
      annotationCountActiveSeqByDocId.delete(docId);
    }
    if (
      wasActiveOwner &&
      !componentUnmounted &&
      sessionEpoch === embedSessionEpoch &&
      annotationCountPendingByDocId.delete(docId) &&
      !closedDocIds.has(docId) &&
      drawings.value.some((d) => d.docId === docId) &&
      !client.isDisposed()
    ) {
      refreshDocumentAnnotationCount(docId, docId === activeDocId.value);
    }
  }
}

function pumpAnnotationCountQueue(): void {
  if (componentUnmounted || client.isDisposed() || activeView.value !== 'library') return;
  while (
    activeAnnotationCountWorkers < MAX_ANNOTATION_COUNT_WORKERS &&
    annotationCountQueue.length > 0
  ) {
    const nextDocId = annotationCountQueue.shift()!;
    annotationCountQueuedSet.delete(nextDocId);
    if (
      !nextDocId ||
      componentUnmounted ||
      client.isDisposed() ||
      closedDocIds.has(nextDocId) ||
      !drawings.value.some((d) => d.docId === nextDocId)
    ) {
      continue;
    }
    if (annotationCountActiveSeqByDocId.has(nextDocId)) {
      annotationCountPendingByDocId.add(nextDocId);
      continue;
    }
    activeAnnotationCountWorkers += 1;
    void runSingleAnnotationCountFetch(nextDocId).finally(() => {
      activeAnnotationCountWorkers = Math.max(0, activeAnnotationCountWorkers - 1);
      if (!componentUnmounted && !client.isDisposed()) {
        pumpAnnotationCountQueue();
      }
    });
  }
}

function refreshDocumentAnnotationCount(docId: string, highPriority = false): void {
  if (
    !docId ||
    componentUnmounted ||
    client.isDisposed() ||
    closedDocIds.has(docId) ||
    !drawings.value.some((d) => d.docId === docId)
  ) {
    return;
  }
  if (annotationCountActiveSeqByDocId.has(docId)) {
    annotationCountPendingByDocId.add(docId);
    return;
  }
  if (!annotationCountQueuedSet.has(docId)) {
    annotationCountQueuedSet.add(docId);
    if (highPriority) {
      annotationCountQueue.unshift(docId);
    } else {
      annotationCountQueue.push(docId);
    }
  }
  pumpAnnotationCountQueue();
}

function enqueueSessionAnnotationCountRefreshes(): void {
  const orderedIds: string[] = [];
  const seen = new Set<string>();
  if (activeDocId.value && drawings.value.some((d) => d.docId === activeDocId.value)) {
    orderedIds.push(activeDocId.value);
    seen.add(activeDocId.value);
  }
  for (const sessionDoc of drawings.value) {
    if (!seen.has(sessionDoc.docId)) {
      orderedIds.push(sessionDoc.docId);
      seen.add(sessionDoc.docId);
    }
  }
  for (const docId of orderedIds) {
    refreshDocumentAnnotationCount(docId, docId === activeDocId.value);
  }
}

const libraryItems = computed<LibraryDrawingItem[]>(() =>
  mergeLibraryDrawings({
    serverSummaries: serverDrawingSummaries.value,
    sessionDrawings: drawings.value,
    activeDocId: activeDocId.value,
    getThumbnail: (docId, sessionDoc) =>
      resolveLibraryThumbnailSrc(
        docId,
        sessionDoc ? getLibraryDocThumbnail(sessionDoc) : null,
        persistedThumbnailsByDocId.value,
      ),
    getAnnotationCount: (docId) => annotationCountByDocId.value[docId] ?? null,
    getFileSizeBytes: (docId) => knownFileSizeByDocId.value[docId] ?? null,
  }),
);

const libraryUnsavedDocIds = computed<Set<string>>(() => {
  void measureVersion.value;
  void revisionsCacheVersion.value;
  void markupVersion.value;
  const unsaved = new Set<string>();
  const serverDocIds = new Set(serverDrawingSummaries.value.map((s) => s.docId));

  for (const doc of drawings.value) {
    if (!serverDocIds.has(doc.docId)) {
      unsaved.add(doc.docId);
    }
    const allRevs: DrawingDetailDto[] = [doc];
    const cachedRevs = revisionsByDocId.get(doc.docId);
    if (cachedRevs) {
      for (const revDoc of cachedRevs.values()) {
        if (revDoc !== doc) allRevs.push(revDoc);
      }
    }
    for (const revDoc of allRevs) {
      for (const lay of revDoc.layouts) {
        if (measureStore.getItems(makeSceneKey(doc.docId, lay.layoutId)).length > 0) {
          unsaved.add(doc.docId);
          break;
        }
      }
      if (unsaved.has(doc.docId)) break;
    }
  }

  for (const [annId, draftText] of Object.entries(markupReplyDrafts.value)) {
    if (!draftText.trim()) continue;
    const mappedDocId = markupReplyDraftDocById.get(annId);
    if (mappedDocId) {
      unsaved.add(mappedDocId);
    } else {
      const matched = markupManager.list().find((m) => m.annotationId === annId);
      if (matched?.docId) {
        unsaved.add(matched.docId);
      } else if (activeDocId.value) {
        unsaved.add(activeDocId.value);
      }
    }
  }

  if (inlineMarkupEditor.value) {
    const edDocId = inlineMarkupEditor.value.docId ?? activeDocId.value;
    if (edDocId) {
      unsaved.add(edDocId);
    }
  }

  return unsaved;
});

async function refreshLibraryDrawings(): Promise<void> {
  if (typeof client.listDrawings !== 'function') {
    return;
  }
  const seq = ++libraryFetchSeq;
  const sessionEpoch = embedSessionEpoch;
  libraryLoading.value = true;
  libraryLoadError.value = null;
  try {
    const list = await client.listDrawings();
    if (seq !== libraryFetchSeq || sessionEpoch !== embedSessionEpoch) return;
    serverDrawingSummaries.value = Array.isArray(list) ? list : [];
    syncPersistedLibraryThumbnails(serverDrawingSummaries.value, sessionEpoch);
  } catch (err) {
    if (seq !== libraryFetchSeq || sessionEpoch !== embedSessionEpoch) return;
    if (isUnauthorizedHttpError(err) && handleStandaloneBearerUnauthorized()) {
      return;
    }
    libraryLoadError.value = err instanceof Error ? err.message : String(err);
  } finally {
    if (seq === libraryFetchSeq && sessionEpoch === embedSessionEpoch) {
      libraryLoading.value = false;
    }
  }
  if (
    seq === libraryFetchSeq &&
    sessionEpoch === embedSessionEpoch &&
    activeView.value === 'library' &&
    !client.isDisposed()
  ) {
    enqueueSessionAnnotationCountRefreshes();
  }
}

function captureUploadRollbackDeleter(): (
  docId: string,
  signal?: AbortSignal,
  rollbackToken?: string,
) => Promise<void> {
  if (
    !client.isDisposed() &&
    typeof (client as { createDrawingRollbackDeleter?: unknown }).createDrawingRollbackDeleter ===
      'function'
  ) {
    return client.createDrawingRollbackDeleter();
  }
  const capturedToken =
    typeof client.getAuthToken === 'function' ? client.getAuthToken() : undefined;
  return async (
    docId: string,
    signal?: AbortSignal,
    rollbackToken?: string,
  ): Promise<void> => {
    if (client.isDisposed() || typeof client.deleteDrawing !== 'function') {
      throw new Error('XCadClient unavailable for staged drawing rollback');
    }
    const currentToken =
      typeof client.getAuthToken === 'function' ? client.getAuthToken() : undefined;
    if (capturedToken !== currentToken) {
      throw new Error('Refusing cross-tenant rollback without isolated credentials');
    }
    await client.deleteDrawing(docId, signal, rollbackToken);
  };
}

function captureRevisionRollbackDeleter(): (
  docId: string,
  revId: string,
  signal?: AbortSignal,
  rollbackToken?: string,
) => Promise<void> {
  const compatClient = client as XCadClientWithRevisionCompat;
  if (!client.isDisposed() && typeof compatClient.createRevisionRollbackDeleter === 'function') {
    return compatClient.createRevisionRollbackDeleter();
  }
  const capturedToken =
    typeof client.getAuthToken === 'function' ? client.getAuthToken() : undefined;
  return async (
    docId: string,
    revId: string,
    signal?: AbortSignal,
    rollbackToken?: string,
  ): Promise<void> => {
    if (client.isDisposed()) {
      throw new Error('XCadClient unavailable for staged revision rollback');
    }
    const currentToken =
      typeof client.getAuthToken === 'function' ? client.getAuthToken() : undefined;
    if (capturedToken !== currentToken) {
      throw new Error('Refusing cross-tenant revision rollback without isolated credentials');
    }
    const runtimeClient = client as XCadClientWithRevisionCompat;
    if (typeof runtimeClient.deleteRevision === 'function') {
      await runtimeClient.deleteRevision(docId, revId, signal, rollbackToken);
    }
  };
}

async function handleUploadSingleFromDialog(
  file: File,
  companionRasters: File[],
  options?: UploadFileProgressOptions,
): Promise<UploadFileOutcome> {
  const sessionEpoch = uploadDialogSessionEpoch;
  if (!(await isUploadSessionAlive(sessionEpoch)) || options?.signal.aborted) {
    const abortErr = new Error('会话已切换或已取消上传');
    abortErr.name = 'AbortError';
    throw abortErr;
  }
  const targetDrawing = uploadTargetDrawing.value;
  const imageChunks = chunkCompanionImageUploads(companionRasters, undefined, {
    maxBatchBytes: MAX_MULTIPART_BODY_BUDGET_BYTES,
    firstBatchReservedBytes: file.size,
  });
  const firstImageChunk = imageChunks[0];
  const extraImageChunks = imageChunks.slice(1);

  if (targetDrawing) {
    const revRollbackDeleter =
      sessionEpoch === embedSessionEpoch && activeRevisionRollbackDeleter
        ? activeRevisionRollbackDeleter
        : captureRevisionRollbackDeleter();
    const compatClient = client as XCadClientWithRevisionCompat;
    if (typeof compatClient.uploadRevision !== 'function') {
      throw new Error('当前客户端不支持更新图纸版本');
    }
    let detail: DrawingDetailWithSize = await compatClient.uploadRevision(
      targetDrawing.docId,
      file,
      file.name,
      firstImageChunk && firstImageChunk.length > 0 ? firstImageChunk : undefined,
      options
        ? {
            signal: options.signal,
            onUploadProgress: options.onUploadProgress,
          }
        : undefined,
    );
    const revKey = makeDocRevKey(detail.docId, detail.revId);
    const revRollbackToken = detail.rollbackToken;
    const boundRevRollbackDeleter = (id: string, rid: string): Promise<void> =>
      revRollbackDeleter(id, rid, undefined, revRollbackToken);
    if (detail.docId && detail.revId) {
      stagedRevDeleterByKey.set(revKey, boundRevRollbackDeleter);
    }
    if (file.size > 0) {
      stagedFileSizeByDocRevKey.set(revKey, file.size);
      if (detail.fileSizeBytes == null) {
        detail = { ...detail, fileSizeBytes: file.size };
      }
    }
    if (sessionEpoch !== embedSessionEpoch || componentUnmounted || client.isDisposed()) {
      stagedRevisionThumbBlobByKey.delete(revKey);
      stagedFileSizeByDocRevKey.delete(revKey);
      if (detail.docId && detail.revId) {
        void boundRevRollbackDeleter(detail.docId, detail.revId)
          .then(() => {
            stagedRevDeleterByKey.delete(revKey);
          })
          .catch(() => {});
      }
      const abortErr = new Error('会话已切换，版本更新已取消');
      abortErr.name = 'AbortError';
      throw abortErr;
    }
    const createdRevId = detail.revId ?? undefined;
    const failedCompanionFiles: File[] = [];
    let companionWarning: string | undefined;

    for (let i = 0; i < extraImageChunks.length; i += 1) {
      if (!(await isUploadSessionAlive(sessionEpoch)) || options?.signal.aborted) {
        if (options?.signal.aborted && sessionEpoch === embedSessionEpoch) {
          companionWarning = '剩余关联配图上传已取消，可通过「补传配图」重试';
          for (let j = i; j < extraImageChunks.length; j += 1) {
            for (const item of extraImageChunks[j]!) {
              if (item.file instanceof File) failedCompanionFiles.push(item.file);
            }
          }
        }
        break;
      }
      const chunk = extraImageChunks[i]!;
      try {
        const updatedCompanion = (await client.uploadCompanionImages(
          detail.docId,
          chunk,
          createdRevId,
        )) as DrawingDetailWithSize;
        if (sessionEpoch !== embedSessionEpoch || componentUnmounted || client.isDisposed()) {
          break;
        }
        detail =
          updatedCompanion.fileSizeBytes == null && detail.fileSizeBytes != null
            ? { ...updatedCompanion, fileSizeBytes: detail.fileSizeBytes }
            : updatedCompanion;
      } catch (err) {
        if (sessionEpoch !== embedSessionEpoch) break;
        const reason = err instanceof Error ? err.message : String(err);
        companionWarning = `部分关联配图上传失败（${reason}），可通过「补传配图」重试`;
        for (let j = i; j < extraImageChunks.length; j += 1) {
          for (const item of extraImageChunks[j]!) {
            if (item.file instanceof File) {
              failedCompanionFiles.push(item.file);
            }
          }
        }
        break;
      }
    }
    return {
      detail,
      ...(failedCompanionFiles.length > 0 ? { failedCompanionFiles } : {}),
      ...(companionWarning ? { companionWarning } : {}),
    };
  }

  const rollbackDeleter =
    sessionEpoch === embedSessionEpoch && activeUploadSessionDeleter
      ? activeUploadSessionDeleter
      : captureUploadRollbackDeleter();
  let detail: DrawingDetailWithSize = await client.uploadDrawingWithAssets(
    file,
    file.name,
    firstImageChunk && firstImageChunk.length > 0 ? firstImageChunk : undefined,
    options
      ? {
          signal: options.signal,
          onUploadProgress: options.onUploadProgress,
        }
      : undefined,
  );
  const revKey = makeDocRevKey(detail.docId, detail.revId);
  if (file.size > 0) {
    stagedFileSizeByDocRevKey.set(revKey, file.size);
    if (detail.fileSizeBytes == null) {
      detail = { ...detail, fileSizeBytes: file.size };
    }
  }
  const docRollbackToken = detail.rollbackToken;
  const boundDocRollbackDeleter = (id: string): Promise<void> =>
    rollbackDeleter(id, undefined, docRollbackToken);
  if (detail.docId) {
    stagedDocDeleterByDocId.set(detail.docId, boundDocRollbackDeleter);
  }
  if (sessionEpoch !== embedSessionEpoch || componentUnmounted || client.isDisposed()) {
    stagedFileSizeByDocRevKey.delete(revKey);
    if (detail.docId) {
      stagedUploadedThumbUrlByDocId.delete(detail.docId);
      void boundDocRollbackDeleter(detail.docId)
        .then(() => {
          stagedDocDeleterByDocId.delete(detail.docId);
        })
        .catch(() => {});
    }
    const abortErr = new Error('会话已切换，上传结果已取消');
    abortErr.name = 'AbortError';
    throw abortErr;
  }
  const createdRevId = detail.revId ?? undefined;
  const failedCompanionFiles: File[] = [];
  let companionWarning: string | undefined;

  for (let i = 0; i < extraImageChunks.length; i += 1) {
    if (
      !(await isUploadSessionAlive(sessionEpoch)) ||
      options?.signal.aborted
    ) {
      if (options?.signal.aborted && sessionEpoch === embedSessionEpoch) {
        companionWarning = '剩余关联配图上传已取消，可通过「补传配图」重试';
        for (let j = i; j < extraImageChunks.length; j += 1) {
          for (const item of extraImageChunks[j]!) {
            if (item.file instanceof File) failedCompanionFiles.push(item.file);
          }
        }
      }
      break;
    }
    const chunk = extraImageChunks[i]!;
    try {
      const updatedCompanion = (await client.uploadCompanionImages(
        detail.docId,
        chunk,
        createdRevId,
      )) as DrawingDetailWithSize;
      if (sessionEpoch !== embedSessionEpoch || componentUnmounted || client.isDisposed()) {
        break;
      }
      detail =
        updatedCompanion.fileSizeBytes == null && detail.fileSizeBytes != null
          ? { ...updatedCompanion, fileSizeBytes: detail.fileSizeBytes }
          : updatedCompanion;
    } catch (err) {
      if (sessionEpoch !== embedSessionEpoch) break;
      const reason = err instanceof Error ? err.message : String(err);
      companionWarning = `部分关联配图上传失败（${reason}），可通过「补传配图」重试`;
      for (let j = i; j < extraImageChunks.length; j += 1) {
        for (const item of extraImageChunks[j]!) {
          if (item.file instanceof File) {
            failedCompanionFiles.push(item.file);
          }
        }
      }
      break;
    }
  }
  return {
    detail,
    ...(failedCompanionFiles.length > 0 ? { failedCompanionFiles } : {}),
    ...(companionWarning ? { companionWarning } : {}),
  };
}

async function handleUploadCompanionFromDialog(
  docId: string,
  companionRasters: File[],
  revId?: string,
  signal?: AbortSignal,
): Promise<UploadFileOutcome> {
  const sessionEpoch = uploadDialogSessionEpoch;
  if (!(await isUploadSessionAlive(sessionEpoch)) || signal?.aborted) {
    const abortErr = new Error('会话已切换或已取消上传');
    abortErr.name = 'AbortError';
    throw abortErr;
  }
  const chunks = chunkCompanionImageUploads(companionRasters, undefined, {
    maxBatchBytes: MAX_MULTIPART_BODY_BUDGET_BYTES,
  });
  let detail: DrawingDetailDto | null = null;
  const failedCompanionFiles: File[] = [];
  let companionWarning: string | undefined;

  for (let i = 0; i < chunks.length; i += 1) {
    if (!(await isUploadSessionAlive(sessionEpoch)) || signal?.aborted) {
      break;
    }
    const chunk = chunks[i]!;
    try {
      detail = await client.uploadCompanionImages(docId, chunk, revId);
    } catch (err) {
      const reason = err instanceof Error ? err.message : String(err);
      companionWarning = `部分关联配图上传失败（${reason}）`;
      for (let j = i; j < chunks.length; j += 1) {
        for (const item of chunks[j]!) {
          if (item.file instanceof File) failedCompanionFiles.push(item.file);
        }
      }
      break;
    }
  }
  if (!detail) {
    throw new Error(companionWarning ?? '关联配图上传失败');
  }
  return {
    detail,
    ...(failedCompanionFiles.length > 0 ? { failedCompanionFiles } : {}),
    ...(companionWarning ? { companionWarning } : {}),
  };
}

async function handleDiscardStagedDrawing(docId: string): Promise<void> {
  stagedUploadedThumbUrlByDocId.delete(docId);
  if (!docId) return;
  const scopedDeleter = stagedDocDeleterByDocId.get(docId);
  if (scopedDeleter) {
    await scopedDeleter(docId);
    stagedDocDeleterByDocId.delete(docId);
    return;
  }
  if (
    uploadDialogSessionEpoch === embedSessionEpoch &&
    activeUploadSessionDeleter &&
    !componentUnmounted
  ) {
    await activeUploadSessionDeleter(docId);
    return;
  }
  if (
    uploadDialogSessionEpoch !== embedSessionEpoch ||
    componentUnmounted ||
    client.isDisposed() ||
    typeof client.deleteDrawing !== 'function'
  ) {
    throw new Error('Staged drawing rollback session unavailable');
  }
  await client.deleteDrawing(docId);
}

async function handleDiscardStagedRevision(docId: string, revId: string): Promise<void> {
  if (!docId || !revId) return;
  const revKey = makeDocRevKey(docId, revId);
  stagedRevisionThumbBlobByKey.delete(revKey);
  stagedFileSizeByDocRevKey.delete(revKey);
  const scopedDeleter = stagedRevDeleterByKey.get(revKey);
  if (scopedDeleter) {
    await scopedDeleter(docId, revId);
    stagedRevDeleterByKey.delete(revKey);
    return;
  }
  if (
    uploadDialogSessionEpoch === embedSessionEpoch &&
    activeRevisionRollbackDeleter &&
    !componentUnmounted
  ) {
    await activeRevisionRollbackDeleter(docId, revId);
    return;
  }
  if (uploadDialogSessionEpoch !== embedSessionEpoch || componentUnmounted || client.isDisposed()) {
    throw new Error('Staged revision rollback session unavailable');
  }
  const compatClient = client as XCadClientWithRevisionCompat;
  if (typeof compatClient.deleteRevision === 'function') {
    await compatClient.deleteRevision(docId, revId);
  }
}

function handleConfirmUploadedDrawings(outcomes: ConfirmedUploadedDrawing[]): void {
  if (uploadDialogSessionEpoch !== embedSessionEpoch || componentUnmounted || client.isDisposed()) {
    return;
  }
  const targetDrawing = uploadTargetDrawing.value;
  if (targetDrawing) {
    const confirmEpoch = embedSessionEpoch;
    const pendingThumbUploads: Promise<void>[] = [];
    for (const outcome of outcomes) {
      const detail = outcome.detail as DrawingDetailWithSize;
      const docId = detail.docId;
      const revKey = makeDocRevKey(docId, detail.revId);
      stagedRevDeleterByKey.delete(revKey);
      const resolvedSize = detail.fileSizeBytes ?? stagedFileSizeByDocRevKey.get(revKey) ?? null;
      stagedFileSizeByDocRevKey.delete(revKey);
      if (resolvedSize && resolvedSize > 0) {
        recordKnownFileSize(docId, resolvedSize);
      }

      const stashedBlob =
        stagedRevisionThumbBlobByKey.get(revKey) ??
        (outcome.thumbnailDataUrl ? dataUrlToBlob(outcome.thumbnailDataUrl) : null);
      stagedRevisionThumbBlobByKey.delete(revKey);

      // Evict stale session scene thumbnails for previous revision layouts so the updated thumbnail displays
      const docThumbPrefix = `${docId}:`;
      let clearedSceneThumb = false;
      const nextSceneThumbs = { ...thumbnailsBySceneKey.value };
      for (const key of Object.keys(nextSceneThumbs)) {
        if (key.startsWith(docThumbPrefix)) {
          delete nextSceneThumbs[key];
          clearedSceneThumb = true;
        }
      }
      if (clearedSceneThumb) {
        thumbnailsBySceneKey.value = nextSceneThumbs;
      }

      if (outcome.thumbnailDataUrl) {
        seedPersistedThumbnail(docId, outcome.thumbnailDataUrl, detail.thumbnailUrl ?? null);
      }
      if (stashedBlob && typeof client.uploadDrawingThumbnail === 'function') {
        pendingThumbUploads.push(
          client
            .uploadDrawingThumbnail(docId, stashedBlob)
            .then((uploaded) => {
              if (
                confirmEpoch === embedSessionEpoch &&
                !componentUnmounted &&
                uploaded?.thumbnailUrl &&
                outcome.thumbnailDataUrl
              ) {
                seedPersistedThumbnail(docId, outcome.thumbnailDataUrl, uploaded.thumbnailUrl);
              }
            })
            .catch(() => {
              // Keep locally seeded preview if server thumbnail upload fails
            }),
        );
      }

      // Immediately update server summary metadata in place
      const summaryIdx = serverDrawingSummaries.value.findIndex((s) => s.docId === docId);
      if (summaryIdx >= 0) {
        const existing = serverDrawingSummaries.value[summaryIdx]!;
        const nextSummaries = [...serverDrawingSummaries.value];
        nextSummaries.splice(summaryIdx, 1, {
          ...existing,
          title: detail.title || existing.title,
          latestRevId: detail.revId ?? existing.latestRevId,
          updatedAtMs: Math.max(existing.updatedAtMs, detail.createdAtMs || Date.now()),
          fileSizeBytes: resolvedSize ?? existing.fileSizeBytes ?? null,
        });
        serverDrawingSummaries.value = nextSummaries;
      }

      const nextSessionDetail: DrawingDetailWithSize =
        resolvedSize && detail.fileSizeBytes == null
          ? { ...detail, fileSizeBytes: resolvedSize }
          : detail;
      cacheRevisionDetail(nextSessionDetail);
      void refreshRevisionsForDoc(docId);

      // Keep in-session drawings synced and background-reload active workbench drawing to latest revision
      const isInSession = drawings.value.some((d) => d.docId === docId);
      if (isInSession) {
        if (activeDocId.value === docId) {
          const prevLayoutNorm = activeLayoutName.value.normalize('NFC').trim();
          const matchedLayout =
            nextSessionDetail.layouts.find(
              (l) => l.name.normalize('NFC').trim() === prevLayoutNorm,
            ) ??
            nextSessionDetail.layouts.find((l) => !l.isPaper) ??
            nextSessionDetail.layouts[0] ??
            null;
          if (matchedLayout) {
            const reqId = ++loadRequestSeq;
            const reloadTitle = nextSessionDetail.title
              ? `正在加载图纸：${nextSessionDetail.title}`
              : DEFAULT_LOADING_TITLE;
            void activateDrawingLayout(
              nextSessionDetail,
              matchedLayout,
              reqId,
              true,
              reloadTitle,
            )
              .catch((err) => {
                if (reqId === loadRequestSeq && !componentUnmounted) {
                  errorMessage.value =
                    err instanceof Error && err.message
                      ? `刷新最新图纸版本失败：${err.message}`
                      : '刷新最新图纸版本失败';
                }
              })
              .finally(() => {
                if (reqId === loadRequestSeq && !componentUnmounted) {
                  clearLoadingProgress(reqId);
                }
              });
          } else {
            upsertDrawing(nextSessionDetail);
          }
        } else {
          upsertDrawing(nextSessionDetail);
          const prevLayId = docLastLayoutMap.get(docId);
          if (prevLayId && !nextSessionDetail.layouts.some((l) => l.layoutId === prevLayId)) {
            docLastLayoutMap.delete(docId);
          }
        }
      }
    }
    uploadDialogOpen.value = false;
    uploadTargetDrawing.value = null;
    pendingUploadDialogFiles.value = [];
    if (pendingThumbUploads.length > 0) {
      void Promise.allSettled(pendingThumbUploads).then(() => {
        if (confirmEpoch === embedSessionEpoch && !componentUnmounted && !client.isDisposed()) {
          void refreshLibraryDrawings();
        }
      });
    } else {
      void refreshLibraryDrawings();
    }
    return;
  }

  for (const outcome of outcomes) {
    const detail = outcome.detail as DrawingDetailWithSize;
    const docId = detail.docId;
    const revKey = makeDocRevKey(docId, detail.revId);
    const resolvedSize = detail.fileSizeBytes ?? stagedFileSizeByDocRevKey.get(revKey) ?? null;
    stagedFileSizeByDocRevKey.delete(revKey);
    if (resolvedSize && resolvedSize > 0) {
      recordKnownFileSize(docId, resolvedSize);
    }
    stagedDocDeleterByDocId.delete(docId);
    const serverThumbUrl =
      stagedUploadedThumbUrlByDocId.get(docId) ?? detail.thumbnailUrl ?? null;
    stagedUploadedThumbUrlByDocId.delete(docId);
    if (outcome.thumbnailDataUrl) {
      seedPersistedThumbnail(docId, outcome.thumbnailDataUrl, serverThumbUrl);
    }
  }
  uploadDialogOpen.value = false;
  uploadTargetDrawing.value = null;
  pendingUploadDialogFiles.value = [];
  if (activeView.value !== 'library') {
    handleSetActiveView('library');
  } else {
    void refreshLibraryDrawings();
  }
}

function cancelPendingLibraryColdOpen(): void {
  if (libraryOpeningReqId !== null) {
    if (libraryOpeningReqId === loadRequestSeq) {
      loadRequestSeq += 1;
      clearLoadingProgress();
    }
    libraryOpeningReqId = null;
    libraryOpeningDocId.value = null;
  }
}

function handleOpenUploadDialog(): void {
  if (!canUploadDrawing.value) return;
  pendingCompareFileOpen = false;
  cancelPendingLibraryColdOpen();
  uploadDialogSessionEpoch = embedSessionEpoch;
  activeUploadSessionDeleter = captureUploadRollbackDeleter();
  activeRevisionRollbackDeleter = null;
  uploadTargetDrawing.value = null;
  uploadDialogOpen.value = true;
}

function handleOpenUpdateVersionDialog(item: LibraryDrawingItem): void {
  if (!canUploadDrawing.value) return;
  pendingCompareFileOpen = false;
  cancelPendingLibraryColdOpen();
  uploadDialogSessionEpoch = embedSessionEpoch;
  activeUploadSessionDeleter = captureUploadRollbackDeleter();
  activeRevisionRollbackDeleter = captureRevisionRollbackDeleter();
  uploadTargetDrawing.value = {
    docId: item.docId,
    title: item.title,
    revNo: item.revNo,
  };
  uploadDialogOpen.value = true;
}

async function handleDeleteDrawingFromLibrary(docId: string): Promise<void> {
  if (!docId || !canDeleteDrawing.value) return;
  if (client.isDisposed() || typeof client.deleteDrawing !== 'function') {
    throw new Error('当前服务连接不可用，无法删除图纸');
  }
  await client.deleteDrawing(docId);

  if (libraryOpeningDocId.value === docId) {
    cancelPendingLibraryColdOpen();
  }
  serverDrawingSummaries.value = serverDrawingSummaries.value.filter((s) => s.docId !== docId);

  // Revoke and clear persisted thumbnail caches for deleted drawing
  inFlightPersistedThumbnailUrls.delete(docId);
  persistedThumbnailSourceUrlByDocId.delete(docId);
  stagedUploadedThumbUrlByDocId.delete(docId);
  if (docId in persistedThumbnailsByDocId.value) {
    revokePersistedThumbnailUrl(persistedThumbnailsByDocId.value[docId]);
    const nextPersisted = { ...persistedThumbnailsByDocId.value };
    delete nextPersisted[docId];
    persistedThumbnailsByDocId.value = nextPersisted;
  }

  // Clear local file size & annotation count & revision caches
  if (docId in knownFileSizeByDocId.value) {
    const nextSizes = { ...knownFileSizeByDocId.value };
    delete nextSizes[docId];
    knownFileSizeByDocId.value = nextSizes;
  }
  annotationCountLatestSeqByDocId.set(docId, ++annotationCountGlobalSeq);
  annotationCountPendingByDocId.delete(docId);
  annotationCountQueuedSet.delete(docId);
  if (docId in annotationCountByDocId.value) {
    const nextCounts = { ...annotationCountByDocId.value };
    delete nextCounts[docId];
    annotationCountByDocId.value = nextCounts;
  }
  // Reuse full session/workbench cleanup path when drawing is in session (or currently active).
  // Retain revisionsByDocId until closeDrawing finishes so all historical revision scenes are evicted.
  if (drawings.value.some((d) => d.docId === docId)) {
    await closeDrawing(docId);
  } else {
    if (revisionsByDocId.has(docId)) {
      revisionsByDocId.delete(docId);
      revisionsCacheVersion.value += 1;
    }
    if (docId in revisionSummariesByDocId.value) {
      const nextRevSummaries = { ...revisionSummariesByDocId.value };
      delete nextRevSummaries[docId];
      revisionSummariesByDocId.value = nextRevSummaries;
    }
    closedDocIds.add(docId);
    measureStore.disposeDocument(docId);
    measureVersion.value += 1;
    markupManager.clearDocScopes(docId);
    snapshotBlobCache.revokeDoc(docId);
  }
}

function handleSetActiveView(next: ActiveAppView): void {
  if (next === activeView.value) return;
  viewNavSeq += 1;
  if (settingsOpen.value) {
    settingsOpen.value = false;
  }
  if (next === 'library') {
    if (contextMenu.value.open) {
      closeContextMenu();
    }
    snapPopoverOpen.value = false;
    if (activeSceneKey.value) {
      void refreshSceneThumbnail(activeSceneKey.value);
    }
    void refreshLibraryDrawings();
  } else {
    cancelPendingLibraryColdOpen();
    annotationCountQueue.length = 0;
    annotationCountQueuedSet.clear();
    annotationCountPendingByDocId.clear();
  }
  activeView.value = next;
}

async function handleOpenDrawingFromLibrary(item: LibraryDrawingItem): Promise<void> {
  const existingSessionDoc = drawings.value.find((d) => d.docId === item.docId) ?? null;
  if (existingSessionDoc) {
    if (existingSessionDoc.docId === activeDocId.value) {
      loadRequestSeq += 1;
      clearLoadingProgress();
      errorMessage.value = null;
      libraryOpeningReqId = null;
      libraryOpeningDocId.value = null;
      if (viewer && !viewer.isDisposed() && activeSceneKey.value && loadedSceneKeys.has(activeSceneKey.value)) {
        viewer.switchScene(activeSceneKey.value);
      }
      activeView.value = 'workbench';
      return;
    }
    libraryOpeningReqId = null;
    libraryOpeningDocId.value = null;
    await selectDrawing(existingSessionDoc);
    return;
  }

  const reqId = ++loadRequestSeq;
  const sessionEpoch = embedSessionEpoch;
  libraryOpeningReqId = reqId;
  libraryOpeningDocId.value = item.docId;
  errorMessage.value = null;
  try {
    const detail = await client.getDrawing(item.docId);
    if (libraryOpeningReqId === reqId) {
      libraryOpeningReqId = null;
      libraryOpeningDocId.value = null;
    }
    if (reqId !== loadRequestSeq || sessionEpoch !== embedSessionEpoch) return;
    closedDocIds.delete(detail.docId);
    upsertDrawing(detail);
    await selectDrawing(detail, { requestSeq: reqId });
    if (reqId === loadRequestSeq && sessionEpoch === embedSessionEpoch && detail.layouts.length === 0) {
      clearLoadingProgress();
    }
  } catch (err) {
    if (reqId === loadRequestSeq && sessionEpoch === embedSessionEpoch) {
      clearLoadingProgress();
      if (isUnauthorizedHttpError(err) && handleStandaloneBearerUnauthorized()) {
        return;
      }
      errorMessage.value = err instanceof Error ? err.message : String(err);
    }
  } finally {
    if (libraryOpeningReqId === reqId) {
      libraryOpeningReqId = null;
      libraryOpeningDocId.value = null;
    }
  }
}

function handleSelectPanMode(): void {
  if (printCropActive.value) {
    cancelPrintCrop(false);
  }
  if (registrationWizard.value?.active) {
    cancelRegistrationWizard();
  }
  if (measureActive.value) {
    exitMeasureMode();
  }
  if (markupActive.value) {
    exitMarkupMode();
  }
  if (searchPanelOpen.value) {
    closeSearchPanel();
  }
  if (bookmarkPanelOpen.value) {
    closeBookmarkPanel();
  }
  if (activeTool.value === 'zoom-window') {
    blurExitedRailFocus('zoom-window');
  }
  activeTool.value = 'pan';
  windowZoomRect.value = null;
  if (viewer && !viewer.isDisposed()) {
    viewer.setTool('pan');
  }
}

type MobileDisplacedPanel =
  | Exclude<ActiveWorkbenchPanel, null>
  | Exclude<ActiveLeftOverlay, null>
  | null;

const mobileDisplacedPanel = ref<MobileDisplacedPanel>(null);
const mobileDisplacedMeasureSubPanel = ref<boolean>(false);
const mobileDisplacedMarkupSubPanel = ref<boolean>(false);
const restoringDisplacedSearchFocusSuppress = ref<boolean>(false);
const restoringDisplacedModePanel = ref<boolean>(false);
let isOutsidePointerDown = false;
let recentOutsidePointerGesture = false;
let pendingDeferredRestorePanel: MobileDisplacedPanel = null;
let deferredDisplacedRestoreTimer: ReturnType<typeof setTimeout> | null = null;
let deferredDisplacedPointerEndHandler: (() => void) | null = null;

function cancelDeferredDisplacedRestore(): void {
  isOutsidePointerDown = false;
  recentOutsidePointerGesture = false;
  pendingDeferredRestorePanel = null;
  if (deferredDisplacedRestoreTimer !== null) {
    clearTimeout(deferredDisplacedRestoreTimer);
    deferredDisplacedRestoreTimer = null;
  }
  if (deferredDisplacedPointerEndHandler && typeof window !== 'undefined') {
    window.removeEventListener('pointerup', deferredDisplacedPointerEndHandler, true);
    window.removeEventListener('pointercancel', deferredDisplacedPointerEndHandler, true);
    deferredDisplacedPointerEndHandler = null;
  }
}

function queueDeferredDisplacedFlush(): void {
  if (deferredDisplacedRestoreTimer !== null) {
    clearTimeout(deferredDisplacedRestoreTimer);
  }
  deferredDisplacedRestoreTimer = setTimeout(() => {
    const toRestore = pendingDeferredRestorePanel;
    cancelDeferredDisplacedRestore();
    if (toRestore !== null) {
      restoreMobileDisplacedPanel(toRestore);
    }
  }, 0);
}

function clearMobileDisplacedIf(panel: Exclude<MobileDisplacedPanel, null>): void {
  if (mobileDisplacedPanel.value === panel) {
    mobileDisplacedPanel.value = null;
  }
  if (pendingDeferredRestorePanel === panel) {
    cancelDeferredDisplacedRestore();
  }
}

function restoreMobileDisplacedPanel(restore: Exclude<MobileDisplacedPanel, null>): void {
  if (
    componentUnmounted ||
    activeView.value !== 'workbench' ||
    activeWorkbenchPanel.value !== null ||
    activeLeftOverlay.value !== null ||
    snapPopoverOpen.value
  ) {
    return;
  }
  if (
    hasOpenModalDialog() ||
    printDialogOpen.value ||
    uploadDialogOpen.value ||
    measureCalibrationOpen.value ||
    clearMarkupsDialogOpen.value ||
    printCropActive.value ||
    Boolean(inlineMarkupEditor.value)
  ) {
    // Retain displaced panel across temporary modal dialogs / print crop / inline markup text editor.
    mobileDisplacedPanel.value = restore;
    return;
  }
  if (restore === 'measure') {
    if (measureActive.value) {
      restoringDisplacedModePanel.value = true;
      activeWorkbenchPanel.value = 'measure';
      void nextTick(() => {
        restoringDisplacedModePanel.value = false;
      });
    }
  } else if (restore === 'markup') {
    if (markupActive.value) {
      restoringDisplacedModePanel.value = true;
      activeWorkbenchPanel.value = 'markup';
      void nextTick(() => {
        restoringDisplacedModePanel.value = false;
      });
    }
  } else if (restore === 'search') {
    restoringDisplacedSearchFocusSuppress.value = true;
    activeLeftOverlay.value = 'search';
    void nextTick(() => {
      restoringDisplacedSearchFocusSuppress.value = false;
    });
    const q = searchQuery.value.trim();
    const currentSearchKey = `${activeSceneKey.value ?? ''}\0${q}\0${searchCaseSensitive.value ? '1' : '0'}`;
    if (
      q &&
      (lastCompletedSearchKey !== currentSearchKey ||
        !searchIndexLoadedKeys.has(activeSceneKey.value ?? ''))
    ) {
      void ensureSearchIndexAndRun();
    }
  } else if (restore === 'bookmarks') {
    activeLeftOverlay.value = 'bookmarks';
  } else {
    activeWorkbenchPanel.value = restore;
  }
}

function handleWindowPointerDownCapture(ev: PointerEvent): void {
  if (!snapPopoverOpen.value || mobileDisplacedPanel.value === null) return;
  const target = ev.target instanceof Element ? ev.target : null;
  const insideSnap = Boolean(
    target?.closest('[data-testid="osnap-popover"], [data-testid="btn-osnap-settings"]'),
  );
  if (!insideSnap) {
    cancelDeferredDisplacedRestore();
    isOutsidePointerDown = true;
    recentOutsidePointerGesture = true;
    const onPointerEnd = () => {
      if (deferredDisplacedPointerEndHandler) {
        window.removeEventListener('pointerup', deferredDisplacedPointerEndHandler, true);
        window.removeEventListener('pointercancel', deferredDisplacedPointerEndHandler, true);
        deferredDisplacedPointerEndHandler = null;
      }
      isOutsidePointerDown = false;
      queueDeferredDisplacedFlush();
    };
    deferredDisplacedPointerEndHandler = onPointerEnd;
    window.addEventListener('pointerup', onPointerEnd, true);
    window.addEventListener('pointercancel', onPointerEnd, true);
  }
}

function handleSnapSettingsOpenUpdate(next: boolean): void {
  if (next) {
    cancelDeferredDisplacedRestore();
  }
  if (next && typeof window !== 'undefined' && window.innerWidth < 776) {
    if (comparePanelOpen.value) {
      pendingCompareFileOpen = false;
      compareUploadIntentSeq += 1;
    }
    // Capture ONLY the panel actually open at the moment OSnap opens; never force-reopen a dismissed panel.
    mobileDisplacedPanel.value = activeWorkbenchPanel.value ?? activeLeftOverlay.value;
    if (activeWorkbenchPanel.value !== null) {
      activeWorkbenchPanel.value = null;
    }
    if (activeLeftOverlay.value !== null) {
      activeLeftOverlay.value = null;
    }
    if (measureSubPanelOpen.value) {
      mobileDisplacedMeasureSubPanel.value = true;
      measureSubPanelOpen.value = false;
    }
    if (markupSubPanelOpen.value) {
      mobileDisplacedMarkupSubPanel.value = true;
      markupSubPanelOpen.value = false;
      stampPickerOpen.value = false;
    }
    snapPopoverOpen.value = true;
    return;
  }
  snapPopoverOpen.value = next;
  if (!next && mobileDisplacedMeasureSubPanel.value) {
    mobileDisplacedMeasureSubPanel.value = false;
    if (measureActive.value && activeView.value === 'workbench') {
      measureSubPanelOpen.value = true;
    }
  }
  if (!next && mobileDisplacedMarkupSubPanel.value) {
    mobileDisplacedMarkupSubPanel.value = false;
    if (markupActive.value && activeView.value === 'workbench') {
      markupSubPanelOpen.value = true;
    }
  }
  if (!next && mobileDisplacedPanel.value !== null) {
    const restore = mobileDisplacedPanel.value;
    mobileDisplacedPanel.value = null;
    if ((isOutsidePointerDown || recentOutsidePointerGesture) && typeof window !== 'undefined') {
      // Defer outside-pointer restoration until after pointerup + click (works for both mouse
      // pointerdown-dismiss and touch click-deferred dismiss so clicking a topbar toggle never double-toggles).
      pendingDeferredRestorePanel = restore;
      if (!isOutsidePointerDown) {
        queueDeferredDisplacedFlush();
      }
    } else {
      restoreMobileDisplacedPanel(restore);
    }
  }
}

watch(activeWorkbenchPanel, (next) => {
  if (next !== null && identityPopoverOpen.value) {
    identityPopoverOpen.value = false;
  }
});

watch(activeView, (view) => {
  if (view !== 'workbench') {
    isCanvasPanning.value = false;
    cancelPointerTelemetryRaf();
  }
  if (identityPopoverOpen.value) {
    identityPopoverOpen.value = false;
  }
});

watch([activeWorkbenchPanel, activeLeftOverlay, activeView], ([panel, leftOverlay, view]) => {
  if (panel !== null || leftOverlay !== null || view !== 'workbench') {
    cancelDeferredDisplacedRestore();
    mobileDisplacedPanel.value = null;
  }
});

watch(
  [activeWorkbenchPanel, activeLeftOverlay, identityPopoverOpen, isNarrowMobile],
  ([panel, leftOverlay, identityOpen, narrow]) => {
    const rightSlotOpen = panel !== null || identityOpen;
    if (narrow && rightSlotOpen && leftOverlay !== null) {
      // Prevent left/right overlap when resizing from desktop to narrow viewport
      activeLeftOverlay.value = null;
    }
    if ((rightSlotOpen || leftOverlay !== null) && narrow && snapPopoverOpen.value) {
      cancelDeferredDisplacedRestore();
      mobileDisplacedPanel.value = null;
      snapPopoverOpen.value = false;
    }
  },
);

watch(
  [
    printDialogOpen,
    uploadDialogOpen,
    measureCalibrationOpen,
    clearMarkupsDialogOpen,
    printCropActive,
    inlineMarkupEditor,
  ],
  ([printOpen, uploadOpen, calOpen, clearOpen, cropActive, inlineEditor]) => {
    if (printOpen || uploadOpen || calOpen || clearOpen || cropActive || inlineEditor) return;
    if (mobileDisplacedPanel.value === null || snapPopoverOpen.value) return;
    void nextTick(() => {
      if (
        mobileDisplacedPanel.value !== null &&
        !snapPopoverOpen.value &&
        !printDialogOpen.value &&
        !uploadDialogOpen.value &&
        !measureCalibrationOpen.value &&
        !clearMarkupsDialogOpen.value &&
        !printCropActive.value &&
        !inlineMarkupEditor.value &&
        !hasOpenModalDialog()
      ) {
        const toRestore = mobileDisplacedPanel.value;
        mobileDisplacedPanel.value = null;
        restoreMobileDisplacedPanel(toRestore);
      }
    });
  },
);

function handleSnapEscapeClose(): void {
  void nextTick(() => {
    (document.querySelector('[data-testid="btn-osnap-settings"]') as HTMLElement | null)?.focus();
  });
}

function handleMinimapNavigate(worldX: number, worldY: number): void {
  if (!viewer || viewer.isDisposed()) return;
  const cam = viewer.getCamera();
  cam.centerX = worldX;
  cam.centerY = worldY;
  // `zoomBy(1)` keeps exact scale while rendering, firing onCameraChange, and updating TileStreamer.
  viewer.zoomBy(1);
  syncCameraSnapshot();
}

async function ensureSearchIndexForActiveLayout(): Promise<boolean> {
  const doc = activeDrawing.value;
  const lay = activeLayout.value;
  if (!doc || !lay) return false;
  const sceneKey = makeSceneKey(doc.docId, lay.layoutId);
  if (searchIndexLoadedKeys.has(sceneKey)) return true;

  const existingLoad = inFlightSearchLoads.get(sceneKey);
  if (existingLoad) {
    return existingLoad;
  }

  const searchUrl =
    lay.searchUrl ??
    `/api/v1/drawings/${encodeURIComponent(doc.docId)}/layouts/${encodeURIComponent(lay.layoutId)}/search.xcf`;

  const loadPromise = (async () => {
    searchLoadingIndex.value = true;
    searchIndexError.value = null;
    try {
      if (viewer && !viewer.isDisposed()) {
        await viewer.loadSearchIndex(sceneKey, searchUrl);
      } else {
        const searchBuf = await client.fetchSearchXcf(searchUrl);
        if (!fallbackSearchBridge) {
          fallbackSearchBridge = new SharedXcfWorkerBridge({ disableWorker: true });
        }
        await fallbackSearchBridge.mountSearchIndex(sceneKey, searchBuf);
      }
      searchIndexLoadedKeys.add(sceneKey);
      return true;
    } catch (err) {
      if (activeSceneKey.value === sceneKey) {
        searchIndexError.value = err instanceof Error ? err.message : String(err);
      }
      return false;
    } finally {
      inFlightSearchLoads.delete(sceneKey);
      if (inFlightSearchLoads.size === 0) {
        searchLoadingIndex.value = false;
      }
    }
  })();

  inFlightSearchLoads.set(sceneKey, loadPromise);
  return loadPromise;
}

async function runActiveSearch(): Promise<void> {
  const reqId = ++searchRequestSeq;
  const query = searchQuery.value.trim();
  const key = activeSceneKey.value;
  if (!key || query.length === 0) {
    lastCompletedSearchKey = '';
    searchResults.value = [];
    activeSearchIndex.value = -1;
    redrawSearchOverlay();
    return;
  }

  const ready = await ensureSearchIndexForActiveLayout();
  if (!ready || reqId !== searchRequestSeq || activeSceneKey.value !== key || !searchPanelOpen.value) {
    return;
  }

  const caseSensitive = searchCaseSensitive.value;
  searchRunning.value = true;
  try {
    const hits =
      viewer && !viewer.isDisposed()
        ? await viewer.searchText(query, { caseSensitive, maxResults: 200 }, key)
        : fallbackSearchBridge
          ? await fallbackSearchBridge.searchText(key, query, {
              caseSensitive,
              maxResults: 200,
            })
          : [];
    if (reqId !== searchRequestSeq || activeSceneKey.value !== key || !searchPanelOpen.value) {
      return;
    }
    lastCompletedSearchKey = `${key}\0${query}\0${caseSensitive ? '1' : '0'}`;
    searchResults.value = hits;
    activeSearchIndex.value = hits.length > 0 ? 0 : -1;
    if (hits.length > 0) {
      await focusSearchMatch(0, hits[0]!);
    } else {
      redrawSearchOverlay();
    }
  } catch (err) {
    if (reqId === searchRequestSeq && activeSceneKey.value === key) {
      searchIndexError.value = err instanceof Error ? err.message : String(err);
    }
  } finally {
    if (reqId === searchRequestSeq) {
      searchRunning.value = false;
    }
  }
}

async function ensureSearchIndexAndRun(): Promise<void> {
  const ready = await ensureSearchIndexForActiveLayout();
  if (ready && searchQuery.value.trim().length > 0) {
    await runActiveSearch();
  }
}

async function focusSearchMatch(index: number, match: TextSearchMatch): Promise<void> {
  activeSearchIndex.value = index;
  if (viewer && !viewer.isDisposed()) {
    const focusBox = computeMatchFocusRteBbox(match);
    await viewer.flyToRteBbox(focusBox, { durationMs: 200, padding: 2.8 });
    syncCameraSnapshot();
  } else {
    redrawSearchOverlay();
  }
}

function handleToggleSearchPanel(): void {
  if (searchPanelOpen.value) {
    closeSearchPanel();
  } else {
    openSearchPanel();
  }
}

function handleSearchQueryUpdate(next: string): void {
  searchQuery.value = next;
  void runActiveSearch();
}

function handleSearchCaseUpdate(next: boolean): void {
  searchCaseSensitive.value = next;
  void runActiveSearch();
}

function handleSelectSearchResult(index: number, match: TextSearchMatch): void {
  void focusSearchMatch(index, match);
}

function handleStepSearchResult(delta: -1 | 1): void {
  const total = searchResults.value.length;
  if (total === 0) return;
  const nextIdx =
    activeSearchIndex.value < 0 ? 0 : (activeSearchIndex.value + delta + total) % total;
  const match = searchResults.value[nextIdx];
  if (match) {
    void focusSearchMatch(nextIdx, match);
  }
}

function handleToggleLayer(layerId: number, visible: boolean): void {
  if (viewer && !viewer.isDisposed()) {
    viewer.setLayerVisibility(layerId, visible);
  }
  layers.value = layers.value.map((l) =>
    l.layerId === layerId ? { ...l, runtimeVisible: visible } : l,
  );
  refreshActiveSnap();
}

function handleShowAllLayers(): void {
  if (viewer && !viewer.isDisposed()) {
    viewer.setAllLayersVisibility(true);
  }
  layers.value = layers.value.map((l) => ({ ...l, runtimeVisible: true }));
  refreshActiveSnap();
}

function handleHideAllLayers(): void {
  if (viewer && !viewer.isDisposed()) {
    viewer.setAllLayersVisibility(false);
  }
  layers.value = layers.value.map((l) => ({ ...l, runtimeVisible: false }));
  refreshActiveSnap();
}

function handleFitExtents(): void {
  if (viewer && !viewer.isDisposed()) {
    viewer.fitExtents();
    syncCameraSnapshot();
  }
}

function handleToggleZoomWindow(): void {
  const next: ViewerTool = activeTool.value === 'zoom-window' ? 'pan' : 'zoom-window';
  if (next === 'zoom-window') {
    compareUploadIntentSeq += 1;
    pendingCompareFileOpen = false;
    if (searchPanelOpen.value) {
      closeSearchPanel();
    }
    if (bookmarkPanelOpen.value) {
      closeBookmarkPanel();
    }
    exitMarkupMode();
    if (measureActive.value || measureLedgerOpen.value) {
      exitMeasureMode();
    }
  } else {
    blurExitedRailFocus('zoom-window');
  }
  activeTool.value = next;
  if (viewer && !viewer.isDisposed()) {
    viewer.setTool(next);
  }
}

function blurFullscreenToolButton(): void {
  if (typeof document === 'undefined') return;
  const active = document.activeElement;
  if (active instanceof HTMLElement && active.getAttribute('data-testid') === 'tool-fullscreen') {
    active.blur();
  }
}

async function handleToggleFullscreen(): Promise<void> {
  if (typeof document === 'undefined') return;
  blurFullscreenToolButton();
  try {
    if (!document.fullscreenElement) {
      await document.documentElement.requestFullscreen?.();
    } else {
      await document.exitFullscreen?.();
    }
  } catch {
    // Fullscreen may be blocked in headless or iframe contexts.
  } finally {
    blurFullscreenToolButton();
  }
}

function handleCanvasContextMenu(ev: MouseEvent): void {
  ev.preventDefault();
  if (activeView.value !== 'workbench' || !hasActiveDrawing.value) {
    return;
  }
  if (twoPointPopoverAnchorWorld.value) {
    handleCancelTwoPointScalePopover();
    return;
  }
  if (twoPointCalActive.value) {
    clearTwoPointCalState();
    if (twoPointCalSource.value === 'dialog') {
      measureCalibrationOpen.value = true;
    }
    return;
  }
  if (markupActive.value) {
    if (hasMarkupDraft.value) {
      if (!commitMultiVertexMarkupDraft()) {
        clearMarkupDraft();
      }
      return;
    }
    // Exit Path 4: right-click on idle canvas exits continuous markup back to 平移
    exitMarkupMode();
    return;
  }
  if (measureActive.value) {
    if (hasMeasureDraft.value) {
      if (!commitMultiVertexMeasureDraft()) {
        clearMeasureDraft();
      }
      return;
    }
    // Exit Path 4: right-click on idle canvas exits continuous measurement back to 平移
    exitMeasureMode();
    return;
  }
  contextMenu.value = { open: true, x: ev.clientX, y: ev.clientY };
}

function closeContextMenu(): void {
  if (contextMenu.value.open) {
    contextMenu.value = { open: false, x: 0, y: 0 };
  }
}

function handleWindowBlur(): void {
  if (isCanvasPanning.value) {
    isCanvasPanning.value = false;
  }
}

function handleWindowKeyDown(ev: KeyboardEvent): void {
  // Shield all workbench shortcuts (Ctrl+Z/Y, Ctrl+P, Ctrl+F, F3, single-key CAD tools) when in 图纸库 view
  // or when 审阅台 has no active drawing loaded yet.
  if (activeView.value !== 'workbench' || !hasActiveDrawing.value) {
    if (ev.key === 'Escape' && !ev.defaultPrevented && !hasOpenModalDialog()) {
      if (settingsOpen.value) {
        ev.preventDefault();
        settingsOpen.value = false;
        return;
      }
      if (errorMessage.value) {
        errorMessage.value = null;
      }
    }
    return;
  }

  // Safe Ctrl/Cmd+Z & Ctrl/Cmd+Shift+Z (or Ctrl+Y) markup undo/redo:
  // NEVER hijack native undo/redo inside editable inputs or open modal dialogs!
  if ((ev.ctrlKey || ev.metaKey) && !ev.altKey) {
    const lower = ev.key.toLowerCase();
    if (lower === 'z' || lower === 'y') {
      if (isEditableEventTarget(ev.target) || hasOpenModalDialog() || clearMarkupsDialogOpen.value) {
        return;
      }
      if (lower === 'z' && !ev.shiftKey) {
        if (markupManager.canUndo()) {
          ev.preventDefault();
          handleMarkupUndo();
        }
        return;
      }
      if ((lower === 'z' && ev.shiftKey) || lower === 'y') {
        if (markupManager.canRedo()) {
          ev.preventDefault();
          handleMarkupRedo();
        }
        return;
      }
    }
  }

  if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === 'p') {
    if (isEditableEventTarget(ev.target) || (hasOpenModalDialog() && !printDialogOpen.value)) {
      return;
    }
    ev.preventDefault();
    handleOpenPrintDialog();
    return;
  }

  if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === 'f') {
    if (hasOpenModalDialog() || clearMarkupsDialogOpen.value || measureCalibrationOpen.value) {
      return;
    }
    ev.preventDefault();
    openSearchPanel();
    return;
  }

  if (ev.key === 'F3') {
    ev.preventDefault();
    if (ev.repeat || measureCalibrationOpen.value || hasOpenModalDialog()) return;
    const targetEl = ev.target instanceof Element ? ev.target : null;
    const inSearchPanel = Boolean(targetEl?.closest('[data-testid="text-search-panel"]'));
    const isNonTextInput =
      targetEl instanceof HTMLInputElement &&
      ['checkbox', 'radio', 'range', 'button', 'submit', 'reset'].includes(
        targetEl.type.toLowerCase(),
      );
    const isTextEditable = !isNonTextInput && isEditableEventTarget(ev.target);
    if (searchPanelOpen.value && searchResults.value.length > 0 && inSearchPanel) {
      handleStepSearchResult(ev.shiftKey ? -1 : 1);
      return;
    }
    if (isTextEditable) return;
    if (ev.shiftKey && !inSearchPanel) {
      handleSnapSettingsOpenUpdate(!snapPopoverOpen.value);
      return;
    }
    setSnapEnabled(!snapEnabled.value);
    return;
  }

  if (ev.key === 'Escape') {
    if (
      ev.defaultPrevented ||
      printDialogOpen.value ||
      measureCalibrationOpen.value ||
      clearMarkupsDialogOpen.value ||
      hasOpenModalDialog()
    ) {
      return;
    }
    if (photoPinLightbox.value) {
      photoPinLightbox.value = null;
      return;
    }
    if (photoPinComposer.value) {
      closePhotoPinComposer();
      return;
    }
    if (printCropActive.value) {
      cancelPrintCrop(true);
      return;
    }
    if (contextMenu.value.open) {
      closeContextMenu();
      return;
    }
    if (stampPickerOpen.value && markupSubPanelOpen.value) {
      stampPickerOpen.value = false;
      return;
    }
    const activeDragEsc = markupManager.getActiveGripDrag();
    if (markupManager.cancelGripDrag()) {
      markupGripPointerId = null;
      if (activeDragEsc) {
        const serverId = resolveAnnotationServerId(activeDragEsc.annotationId);
        if (!serverId.startsWith('local-ann-')) {
          collabClient?.sendGripDrag(serverId, { params: [] }, false);
        }
      }
      flushAfterGripDragEnded(activeDragEsc?.annotationId ?? null, false);
      markupVersion.value += 1;
      return;
    }
    if (searchPanelOpen.value) {
      closeSearchPanel();
      return;
    }
    if (snapPopoverOpen.value) {
      snapPopoverOpen.value = false;
      handleSnapEscapeClose();
      return;
    }
    if (settingsOpen.value) {
      settingsOpen.value = false;
      return;
    }
    if (bookmarkPanelOpen.value) {
      closeBookmarkPanel();
      return;
    }
    if (layoutPanelOpen.value) {
      layoutPanelOpen.value = false;
      return;
    }
    if (layerPanelOpen.value) {
      layerPanelOpen.value = false;
      return;
    }
    if (inlineMarkupEditor.value) {
      cancelInlineMarkupEditor(false, { restoreReviewStage2: true });
      return;
    }
    if (registrationWizard.value?.active) {
      cancelRegistrationWizard();
      return;
    }
    if (twoPointPopoverAnchorWorld.value) {
      handleCancelTwoPointScalePopover();
      return;
    }
    if (twoPointCalActive.value) {
      clearTwoPointCalState();
      if (twoPointCalSource.value === 'dialog') {
        measureCalibrationOpen.value = true;
      }
      return;
    }
    if (comparePanelOpen.value) {
      pendingCompareFileOpen = false;
      compareUploadIntentSeq += 1;
      comparePanelOpen.value = false;
      return;
    }
    if (hasMeasureDraft.value) {
      clearMeasureDraft();
      return;
    }
    if (hasMarkupDraft.value) {
      clearMarkupDraft();
      return;
    }
    if (selectedMarkupId.value) {
      selectedMarkupId.value = null;
      markupManager.select(null);
      markupVersion.value += 1;
      return;
    }
    if (measureActive.value) {
      exitMeasureMode();
      return;
    }
    if (markupActive.value) {
      exitMarkupMode();
      return;
    }
    if (activeTool.value === 'zoom-window') {
      activeTool.value = 'pan';
      windowZoomRect.value = null;
      viewer?.setTool('pan');
      blurExitedRailFocus('zoom-window');
      return;
    }
    if (measureSelectionCapsuleActive.value) {
      selectedMeasureId.value = null;
      measureSelectionCapsuleActive.value = false;
      return;
    }
    if (markupListOpen.value) {
      markupListOpen.value = false;
      return;
    }
    if (measureLedgerOpen.value) {
      measureLedgerOpen.value = false;
      return;
    }
    if (conflictBanner.value) {
      handleDismissConflictBanner();
      return;
    }
    if (measureNotice.value) {
      clearMeasureNotice();
      return;
    }
    if (errorMessage.value) {
      errorMessage.value = null;
      return;
    }
    if (snapBasePoint.value) {
      clearSnapBasePoint();
    }
    return;
  }

  // Strictly shield single-key CAD shortcuts inside editable fields, open popovers, open modal dialogs, non-workbench view, or modifier chords.
  const targetInPopover =
    ev.target instanceof Element &&
    Boolean(ev.target.closest('[data-popover-content="true"], [data-testid="osnap-popover"]'));
  const activeInPopover =
    typeof document !== 'undefined' &&
    document.activeElement instanceof Element &&
    Boolean(
      document.activeElement.closest('[data-popover-content="true"], [data-testid="osnap-popover"]'),
    );
  if (
    ev.ctrlKey ||
    ev.metaKey ||
    ev.altKey ||
    activeView.value !== 'workbench' ||
    measureCalibrationOpen.value ||
    clearMarkupsDialogOpen.value ||
    hasOpenModalDialog() ||
    targetInPopover ||
    activeInPopover ||
    isEditableEventTarget(ev.target)
  ) {
    return;
  }

  if (ev.key === 'Backspace' && markupActive.value && hasMarkupDraft.value) {
    markupDraftPointsWcs.value = markupDraftPointsWcs.value.slice(0, -1);
    if (markupDraftPointsWcs.value.length === 0) {
      clearMarkupDraft();
    }
    ev.preventDefault();
    return;
  }

  const isInteractiveActionTarget =
    ev.target instanceof Element &&
    Boolean(
      ev.target.closest(
        'button, a, summary, [role="button"], [role="switch"], [role="tab"], [role="radio"], [role="checkbox"]',
      ),
    );

  if (
    ev.key === 'Enter' &&
    !isInteractiveActionTarget &&
    markupActive.value &&
    hasMarkupDraft.value
  ) {
    if (commitMultiVertexMarkupDraft()) {
      ev.preventDefault();
    }
    return;
  }

  if (
    (ev.key === 'Delete' || ev.key === 'Backspace') &&
    selectedMarkupId.value &&
    markupsVisible.value &&
    !measureActive.value &&
    !comparePanelOpen.value &&
    !printCropActive.value &&
    activeTool.value !== 'zoom-window' &&
    !hasMarkupDraft.value &&
    !hasMeasureDraft.value &&
    !registrationWizard.value?.active &&
    canDeleteSelectedMarkup.value
  ) {
    ev.preventDefault();
    handleDeleteSelectedMarkup();
    return;
  }

  if (ev.key === 'Backspace' && registrationWizard.value?.active) {
    if (undoRegistrationStep()) {
      ev.preventDefault();
    }
    return;
  }

  if (ev.key === 'Backspace' && (measureActive.value || twoPointCalActive.value)) {
    if (undoMeasureDraftVertex()) {
      ev.preventDefault();
      return;
    }
  }

  if (
    (ev.key === 'Delete' || ev.key === 'Backspace') &&
    selectedMeasureId.value &&
    measureSelectionCapsuleActive.value &&
    selectedMeasureItem.value &&
    !twoPointCalActive.value &&
    !twoPointPopoverAnchorWorld.value &&
    !markupActive.value &&
    !comparePanelOpen.value &&
    !printCropActive.value &&
    activeTool.value !== 'zoom-window' &&
    !hasMeasureDraft.value &&
    !hasMarkupDraft.value &&
    !registrationWizard.value?.active
  ) {
    ev.preventDefault();
    handleRemoveMeasurement(selectedMeasureId.value);
    return;
  }

  if (
    ev.key === 'Enter' &&
    !isInteractiveActionTarget &&
    measureActive.value &&
    !twoPointCalActive.value
  ) {
    if (commitMultiVertexMeasureDraft()) {
      ev.preventDefault();
    }
    return;
  }

  const key = ev.key.toLowerCase();
  if (key === 'f') {
    ev.preventDefault();
    handleFitExtents();
  } else if (key === 'z') {
    if (ev.repeat) return;
    ev.preventDefault();
    handleToggleZoomWindow();
  } else if (key === 'l') {
    if (ev.repeat) return;
    ev.preventDefault();
    handleToggleLayerPanel();
  } else if (key === 'm') {
    if (ev.repeat) return;
    ev.preventDefault();
    handleToggleMeasureMode();
  } else if (key === 'a') {
    if (ev.repeat) return;
    ev.preventDefault();
    handleToggleMarkupMode();
  } else if (key === 'p') {
    if (ev.repeat) return;
    ev.preventDefault();
    handleSelectPanMode();
  } else if (key === 'b') {
    if (ev.repeat) return;
    ev.preventDefault();
    handleToggleBookmarkPanel();
  }
}

function handleWindowPointerDown(ev: PointerEvent): void {
  if (!contextMenu.value.open) return;
  const target = ev.target as HTMLElement | null;
  if (!target?.closest('[data-testid="canvas-context-menu"]')) {
    closeContextMenu();
  }
}

function handleFullscreenChange(): void {
  isFullscreen.value = Boolean(document.fullscreenElement);
  blurFullscreenToolButton();
}

function handleWindowResize(): void {
  if (typeof window !== 'undefined') {
    isNarrowMobile.value = window.innerWidth < 776;
  }
  syncCameraSnapshot();
  syncWatermarkOverlay();
}

function readUiFontSans(): string {
  if (typeof window === 'undefined' || typeof getComputedStyle !== 'function') {
    return '';
  }
  return getComputedStyle(document.documentElement).getPropertyValue('--font-sans').trim();
}

function syncWatermarkOverlay(): void {
  const effectiveEnabled = watermarkEnforced.value || watermarkEnabled.value;
  if (viewer && !viewer.isDisposed()) {
    const today = new Date().toISOString().slice(0, 10);
    const revLabel = activeDrawing.value?.revNo ? `V${activeDrawing.value.revNo}` : '';
    viewer.setWatermarkEnforced(watermarkEnforced.value);
    viewer.setWatermark({
      enabled: effectiveEnabled,
      opacity: watermarkOpacity.value,
      angleDeg: watermarkAngleDeg.value,
      user: reviewerName.value,
      role: reviewerRoleLabel.value ?? '',
      docTitle: activeDrawing.value?.title ?? '',
      rev: revLabel,
      date: today,
      fontFamily: readUiFontSans(),
      theme: resolvedTheme.value,
    });
    if (watermarkOverlayCanvasRef.value) {
      viewer.renderWatermarkToCanvas(watermarkOverlayCanvasRef.value);
    }
  }
}

function handleSetWatermarkEnabled(next: boolean): void {
  if (watermarkEnforced.value) {
    watermarkEnabled.value = true;
    syncWatermarkOverlay();
    return;
  }
  watermarkEnabled.value = next;
  syncWatermarkOverlay();
}

function handleSetWatermarkOpacity(next: number): void {
  watermarkOpacity.value = watermarkEnforced.value ? Math.max(0.08, next) : next;
  syncWatermarkOverlay();
}

function handleSetWatermarkAngleDeg(next: number): void {
  watermarkAngleDeg.value = next;
  syncWatermarkOverlay();
}

watch([activeDocId, activeLayoutName, activeRevId], () => {
  printWindowCropBbox.value = null;
});

const activeDocScope = ref<string | null>(null);
let embedInitQueue: Promise<unknown> = Promise.resolve();

function handleOpenPrintDialog(): void {
  if (!canExportDrawing.value) return;
  if (printCropActive.value) {
    cancelPrintCrop(false);
  }
  printDialogOpen.value = true;
}

function handleRequestPrintWindowCrop(): void {
  printDialogOpen.value = false;
  compareUploadIntentSeq += 1;
  pendingCompareFileOpen = false;
  if (searchPanelOpen.value) {
    closeSearchPanel();
  }
  if (bookmarkPanelOpen.value) {
    closeBookmarkPanel();
  }
  if (measureActive.value || measureLedgerOpen.value) exitMeasureMode();
  if (markupActive.value || markupListOpen.value) exitMarkupMode();
  if (activeTool.value === 'zoom-window') {
    activeTool.value = 'pan';
    windowZoomRect.value = null;
    viewer?.setTool('pan');
    blurExitedRailFocus('zoom-window');
  }
  printCropActive.value = true;
  printCropRect.value = null;
}

function cancelPrintCrop(reopenDialog: boolean): void {
  printCropActive.value = false;
  printCropRect.value = null;
  printCropPointerId = null;
  if (reopenDialog) {
    printDialogOpen.value = true;
  }
}

function createOverlayCaptureCallbacks(
  includeMarkups: boolean,
  includeMeasurements: boolean,
  paperLight: boolean,
  monochrome: boolean,
) {
  const drawMarkups =
    includeMarkups && markupsVisible.value && activeMarkupItems.value.length > 0
      ? (ctx2d: CanvasRenderingContext2D, width: number, height: number, capCam: CadCamera) => {
          const tmp = document.createElement('canvas');
          tmp.width = width;
          tmp.height = height;
          drawMarkupOverlay(
            tmp,
            capCam,
            markupManager,
            activeMarkupItems.value,
            null,
            true,
            null,
            getViewportClipPolygonWcs,
            undefined,
            { dprOverride: 1, paperLight },
          );
          ctx2d.drawImage(tmp, 0, 0, width, height);
        }
      : undefined;

  const drawMeasurements =
    includeMeasurements && activeMeasureItems.value.length > 0
      ? (ctx2d: CanvasRenderingContext2D, width: number, height: number, capCam: CadCamera) => {
          const tmp = document.createElement('canvas');
          tmp.width = width;
          tmp.height = height;
          drawMeasurementOverlay(
            tmp,
            capCam,
            activeMeasureItems.value,
            null,
            null,
            getViewportClipPolygonRte,
            { dprOverride: 1, paperLight, monochrome, drawCalloutLabels: true },
          );
          ctx2d.drawImage(tmp, 0, 0, width, height);
        }
      : undefined;

  return { drawMarkups, drawMeasurements };
}

async function handleCapturePrintPreview(
  req: PrintExportRequest,
): Promise<PrintExportPreviewResult> {
  if (!canExportDrawing.value) {
    throw new Error('Current session lacks drawing:export capability');
  }
  if (!viewer || viewer.isDisposed()) {
    throw new Error('渲染引擎尚未就绪');
  }
  syncWatermarkOverlay();
  const monochrome = req.plotStyle === 'monochrome';
  const paperLight = monochrome || resolvedTheme.value === 'light';
  const { drawMarkups, drawMeasurements } = createOverlayCaptureCallbacks(
    req.includeMarkups,
    req.includeMeasurements,
    paperLight,
    monochrome,
  );
  const res = await viewer.captureViewport({
    scope: req.scope,
    ...(req.windowBboxWcs ? { windowBboxWcs: req.windowBboxWcs } : {}),
    maxDimension: req.maxDimension,
    plotStyle: req.plotStyle,
    plottableOnly: req.plottableOnly,
    includeMarkups: req.includeMarkups,
    includeMeasurements: req.includeMeasurements,
    includeWatermark: watermarkEnforced.value || req.includeWatermark,
    watermark: { fontFamily: readUiFontSans() },
    ...(drawMarkups ? { drawMarkups } : {}),
    ...(drawMeasurements ? { drawMeasurements } : {}),
  });
  return {
    width: res.width,
    height: res.height,
    dataUrl: res.dataUrl,
    blob: res.blob,
    watermarkApplied: res.watermarkApplied,
  };
}

function applyDemoSlotIdentity(slot: { sub: string; displayName: string; avatarText: string }): void {
  reviewerSub.value = slot.sub;
  reviewerName.value = slot.displayName;
  reviewerAvatarText.value = slot.avatarText;
  reviewerRoleLabel.value = null;
  stampCustomAuthor.value = slot.displayName;
  if (!client.isDisposed() && typeof client.setUserIdentity === 'function') {
    client.setUserIdentity({
      userSub: slot.sub,
      userName: slot.displayName,
    });
    installedDemoHeadersOnClient = true;
  }
  collabClient?.updateIdentity({
    sub: slot.sub,
    displayName: slot.displayName,
  });
}

function ensureOpenDemoIdentitySlot(): void {
  if (!demoSlotHandle) {
    demoSlotHandle = acquireDemoIdentitySlot({
      onSlotChange: (next) => {
        if (componentUnmounted || authMode.value === 'bearer') return;
        applyDemoSlotIdentity(next);
      },
    });
  }
  applyDemoSlotIdentity(demoSlotHandle.identity);
}

function releaseOpenDemoIdentitySlot(): void {
  demoSlotHandle?.release();
  demoSlotHandle = null;
  reviewerAvatarText.value = null;
  if (installedDemoHeadersOnClient && !client.isDisposed() && typeof client.setUserIdentity === 'function') {
    client.setUserIdentity({ userSub: '', userName: '' });
  }
  installedDemoHeadersOnClient = false;
}

function applySessionMetadata(session: {
  authMode?: string;
  userSub?: string;
  userName?: string;
  roleLabel?: string | null;
  capabilities?: readonly XCadCapability[];
  watermarkEnforced?: boolean;
  docScope?: string | null;
  embedAllowedOrigins?: string[];
}): void {
  if (session.authMode) authMode.value = session.authMode;
  if (Array.isArray(session.capabilities)) {
    sessionCapabilities.value = new Set(session.capabilities);
  } else if (session.authMode === 'open') {
    sessionCapabilities.value = new Set(ALL_WORKBENCH_CAPABILITIES);
  }
  if (authMode.value === 'bearer') {
    ssoStatus.value = null;
    ssoRedirectTriggered = false;
    releaseOpenDemoIdentitySlot();
    if (session.roleLabel !== undefined) {
      const trimmed = session.roleLabel?.trim() ?? '';
      reviewerRoleLabel.value = trimmed.length > 0 ? trimmed : null;
    }
    if (session.userName) {
      reviewerName.value = session.userName;
      stampCustomAuthor.value = session.userName;
    }
    if (session.userSub) reviewerSub.value = session.userSub;
  } else {
    if (!callerConfiguredIdentityOnMount) {
      ensureOpenDemoIdentitySlot();
    } else {
      reviewerAvatarText.value = null;
    }
    if (
      session.userSub &&
      session.userSub !== 'open-reviewer' &&
      session.userSub !== 'local-reviewer'
    ) {
      reviewerSub.value = session.userSub;
    }
    if (
      session.userName &&
      session.userName !== '审图员' &&
      session.userName !== '演示用户'
    ) {
      reviewerName.value = session.userName;
      stampCustomAuthor.value = session.userName;
    }
    reviewerRoleLabel.value = null;
  }
  if (session.docScope !== undefined) {
    activeDocScope.value = session.docScope;
  }
  if (session.watermarkEnforced) {
    watermarkEnforced.value = true;
    watermarkEnabled.value = true;
  }
  if (Array.isArray(session.embedAllowedOrigins)) {
    embedAllowedOrigins.value = [...session.embedAllowedOrigins];
  }
  syncWatermarkOverlay();
}

async function handleSerializedEmbedInit(
  payload: Parameters<NonNullable<EmbedBridgeHandlers['onInit']>>[0],
): Promise<{ initialized: boolean; authMode: string; watermarkEnforced: boolean }> {
  if (payload.bearerToken && typeof client.setAuthToken === 'function') {
    const prevToken = typeof client.getAuthToken === 'function' ? client.getAuthToken() : undefined;
    const prevSub = reviewerSub.value;
    const prevDocScope = activeDocScope.value;
    let releaseAuthTransition!: () => void;
    const transitionPromise = new Promise<void>((res) => {
      releaseAuthTransition = res;
    });
    embedAuthTransitionPromise = transitionPromise;
    let session: Awaited<ReturnType<typeof client.getSession>>;
    let subChanged = false;
    let scopeChanged = false;
    let readRevoked = false;
    let tenantSwitched = false;
    try {
      client.setAuthToken(payload.bearerToken);
      try {
        session = await client.getSession();
      } catch (err) {
        client.setAuthToken(prevToken);
        throw err;
      }
      if (!componentUnmounted && !client.isDisposed()) {
        const nextDocScope = session.docScope ?? null;
        subChanged = Boolean(session.userSub && prevSub && session.userSub !== prevSub);
        scopeChanged = Boolean(
          prevToken && prevToken !== payload.bearerToken && nextDocScope !== prevDocScope,
        );
        applySessionMetadata(session);
        initOrUpdateEmbedBridge();
        readRevoked = !sessionCapabilities.value.has('drawing:read');
        if (!canUploadDrawing.value) {
          uploadDialogOpen.value = false;
          uploadTargetDrawing.value = null;
        }
        if (!canExportDrawing.value) {
          printDialogOpen.value = false;
          printCropActive.value = false;
          printCropRect.value = null;
          printCropPointerId = null;
        }
        if (!canManageAnnotation.value) {
          clearMarkupsDialogOpen.value = false;
        }
        if (subChanged || scopeChanged || readRevoked) {
          tenantSwitched = true;
          // Always invalidate any in-flight openDrawingById/loadLayout/uploads and clear tenant library caches
          // from the prior session, even when no tabs have mounted yet.
          embedSessionEpoch += 1;
          embedSessionKey.value += 1;
          loadRequestSeq += 1;
          clearLoadingProgress();
          libraryFetchSeq += 1;
          serverDrawingSummaries.value = [];
          knownFileSizeByDocId.value = {};
          clearAllPersistedThumbnails();
          libraryLoading.value = false;
          libraryLoadError.value = null;
          libraryOpeningReqId = null;
          libraryOpeningDocId.value = null;
          uploadDialogOpen.value = false;
          uploadTargetDrawing.value = null;
          photoPinLightbox.value = null;
          activeUploadSessionDeleter = null;
          activeRevisionRollbackDeleter = null;
          stagedRevisionThumbBlobByKey.clear();
          stagedFileSizeByDocRevKey.clear();
          pendingCompareFileOpen = false;
          compareUploadIntentSeq += 1;
          resetMarkupFilters();
          markupReplyDrafts.value = {};
          markupReplyDraftDocById.clear();
          annotationCountByDocId.value = {};
          for (const id of annotationCountLatestSeqByDocId.keys()) {
            annotationCountLatestSeqByDocId.set(id, ++annotationCountGlobalSeq);
          }
          annotationCountActiveSeqByDocId.clear();
          annotationCountPendingByDocId.clear();
          annotationCountQueuedSet.clear();
          annotationCountQueue.length = 0;
        }
      }
    } finally {
      if (embedAuthTransitionPromise === transitionPromise) {
        embedAuthTransitionPromise = null;
      }
      releaseAuthTransition();
    }
    if (!componentUnmounted && !client.isDisposed()) {
      if (tenantSwitched && drawings.value.length > 0) {
        const openIds = drawings.value.map((d) => d.docId);
        for (const openId of openIds) {
          await closeDrawing(openId);
        }
      }
      collabClient?.dispose();
      collabClient = null;
      initCollabClient();
      const activeCollab = collabClient as CollabRoomClient | null;
      if (!subChanged && !scopeChanged && !readRevoked && activeDocId.value) {
        activeCollab?.connect(activeDocId.value, activeLayoutName.value);
      }
      if (tenantSwitched && !readRevoked && !payload.docId && activeView.value === 'library') {
        void refreshLibraryDrawings();
      }
    }
  }
  if (payload.theme) {
    setThemePreference(payload.theme);
  }
  if (payload.watermark) {
    const wm: Partial<WatermarkConfig> = payload.watermark;
    if (typeof wm.enabled === 'boolean') handleSetWatermarkEnabled(wm.enabled);
    if (typeof wm.opacity === 'number') handleSetWatermarkOpacity(wm.opacity);
    if (typeof wm.angleDeg === 'number') handleSetWatermarkAngleDeg(wm.angleDeg);
  }
  if (payload.docId) {
    try {
      await openDrawingById(payload.docId, payload.revId, true);
      if (payload.layoutName && activeDrawing.value) {
        const match = activeDrawing.value.layouts.find(
          (l) => l.name.toLowerCase() === payload.layoutName!.toLowerCase(),
        );
        if (match) {
          await loadLayout(match, true);
        }
      }
    } finally {
      if (activeView.value === 'library' && !componentUnmounted && !client.isDisposed()) {
        void refreshLibraryDrawings();
      }
    }
  }
  return {
    initialized: true,
    authMode: authMode.value,
    watermarkEnforced: watermarkEnforced.value,
  };
}

function initOrUpdateEmbedBridge(): void {
  if (typeof window === 'undefined') return;
  const devParentOrigin = window.location?.search
    ? new URLSearchParams(window.location.search).get('parentOrigin')
    : null;
  const policy = {
    allowedOrigins: embedAllowedOrigins.value,
    authMode: (authMode.value === 'bearer' ? 'bearer' : 'open') as 'open' | 'bearer',
    devParentOrigin,
  };
  if (embedBridge) {
    embedBridge.updatePolicy(policy);
    return;
  }
  embedBridge = new XCadEmbedBridge({
    ...policy,
    handlers: {
      onInit: (payload) => {
        const next = embedInitQueue
          .catch(() => {})
          .then(() => handleSerializedEmbedInit(payload));
        embedInitQueue = next;
        return next;
      },
      onOpenDrawing: async ({ docId, revId, layoutName }) => {
        await openDrawingById(docId, revId, true);
        if (layoutName && activeDrawing.value) {
          const match = activeDrawing.value.layouts.find(
            (l) => l.name.toLowerCase() === layoutName.toLowerCase(),
          );
          if (match) await loadLayout(match, true);
        }
        return { docId, revId: activeRevId.value, layoutName: activeLayoutName.value };
      },
      onSwitchLayout: async ({ layoutId, layoutName }) => {
        const doc = activeDrawing.value;
        if (!doc) {
          throw new Error('No active drawing loaded');
        }
        const match = doc.layouts.find(
          (l) =>
            (layoutId && l.layoutId === layoutId) ||
            (layoutName && l.name.toLowerCase() === layoutName.toLowerCase()),
        );
        if (!match) {
          throw new Error(`Layout '${layoutId ?? layoutName ?? ''}' not found`);
        }
        await loadLayout(match, true);
        return { switched: true, layoutId: match.layoutId, layoutName: match.name };
      },
      onSetLayerVisible: ({ layerId, visible }) => {
        handleToggleLayer(layerId, visible);
        return { layerId, visible };
      },
      onFlyToBbox: async ({ bboxWcs, padding }) => {
        if (viewer && !viewer.isDisposed()) {
          await viewer.flyToBbox(bboxWcs, padding !== undefined ? { padding } : {});
        }
        return { flown: true };
      },
      onFocusAnnotation: async ({ annotationId }) => {
        const item = markupManager.get(annotationId);
        if (!item) return { focused: false };
        await handleFocusAnnotation(item);
        return { focused: true, annotationId };
      },
      onWcsToScreen: ({ x, y }) => {
        if (!viewer || viewer.isDisposed()) return null;
        return viewer.wcsToScreen(x, y);
      },
      onScreenToWcs: ({ x, y }) => {
        if (!viewer || viewer.isDisposed()) return null;
        return viewer.screenToWcs(x, y);
      },
      onSetWatermark: ({ config }) => {
        if (typeof config.enabled === 'boolean') handleSetWatermarkEnabled(config.enabled);
        if (typeof config.opacity === 'number') handleSetWatermarkOpacity(config.opacity);
        if (typeof config.angleDeg === 'number') handleSetWatermarkAngleDeg(config.angleDeg);
        return viewer && !viewer.isDisposed() ? viewer.getWatermark() : null;
      },
      onCaptureViewport: async ({ options }) => {
        if (!canExportDrawing.value) {
          throw new Error('Current session lacks drawing:export capability');
        }
        if (!viewer || viewer.isDisposed()) {
          throw new Error('Viewer is not ready');
        }
        syncWatermarkOverlay();
        const opts: CaptureViewportOptions = options ?? {};
        const monochrome = opts.plotStyle === 'monochrome';
        const paperLight =
          monochrome ||
          opts.paperThemeOverride === 'light' ||
          resolvedTheme.value === 'light';
        const { drawMarkups, drawMeasurements } = createOverlayCaptureCallbacks(
          opts.includeMarkups !== false,
          opts.includeMeasurements !== false,
          paperLight,
          monochrome,
        );
        const cap = await viewer.captureViewport({
          ...opts,
          watermark: { ...opts.watermark, fontFamily: readUiFontSans() },
          ...(drawMarkups ? { drawMarkups } : {}),
          ...(drawMeasurements ? { drawMeasurements } : {}),
        });
        return {
          width: cap.width,
          height: cap.height,
          dataUrl: cap.dataUrl,
          watermarkApplied: cap.watermarkApplied,
        };
      },
      onGetState: () => ({
        docId: activeDocId.value,
        revId: activeRevId.value,
        layoutName: activeLayoutName.value,
        zoomPercent: zoomPercent.value,
        theme: resolvedTheme.value,
        watermarkEnforced: watermarkEnforced.value,
        watermarkEnabled: watermarkEnforced.value || watermarkEnabled.value,
      }),
    },
  });
  embedBridge.start();
}

function handleStorageSync(ev: StorageEvent): void {
  if (ev.key !== THEME_STORAGE_KEY) return;
  themePreference.value =
    ev.newValue === 'dark' || ev.newValue === 'light' || ev.newValue === 'gray'
      ? ev.newValue
      : 'dark';
  applyThemeToDocument();
}

watch(searchPanelOpen, (isOpen) => {
  if (!isOpen) {
    redrawSearchOverlay();
  }
});

watch(
  () => [searchPanelOpen.value, activeSearchIndex.value],
  async () => {
    await nextTick();
    redrawSearchOverlay();
  },
);

function handleCollabPresenceChange(peers: CollabPresenceUser[]): void {
  collabPeers.value = peers;
  const liveIds = new Set(peers.map((p) => p.clientId));
  let dirty = false;
  for (const cid of Array.from(remoteCursorsMap.keys())) {
    if (!liveIds.has(cid)) {
      remoteCursorsMap.delete(cid);
      dirty = true;
    }
  }
  for (const [key, ghost] of Array.from(remoteGripGhostsMap.entries())) {
    if (!liveIds.has(ghost.clientId)) {
      remoteGripGhostsMap.delete(key);
      dirty = true;
    }
  }
  if (dirty) {
    collabVersion.value += 1;
  }
}

function handleCollabCursorMove(ev: CollabCursorEvent): void {
  const existing = remoteCursorsMap.get(ev.clientId);
  const colorKey = existing?.colorKey ?? pickPeerColorKey(ev.clientId);
  remoteCursorsMap.set(ev.clientId, {
    clientId: ev.clientId,
    displayName: ev.user.displayName,
    roleLabel: ev.user.roleLabel,
    targetX: ev.x,
    targetY: ev.y,
    renderX: existing ? existing.renderX : ev.x,
    renderY: existing ? existing.renderY : ev.y,
    colorKey,
    updatedAtMs: Date.now(),
  });
  collabVersion.value += 1;
}

function handleCollabGripDrag(ev: CollabGripDragEvent): void {
  const key = `${ev.clientId}:${ev.annotationId}`;
  if (!ev.active) {
    if (remoteGripGhostsMap.delete(key)) {
      collabVersion.value += 1;
    }
    return;
  }
  const target = markupManager.get(ev.annotationId);
  if (!target || ev.geometry.params.length === 0) return;
  remoteGripGhostsMap.set(key, {
    clientId: ev.clientId,
    displayName: ev.user.displayName,
    annotationId: ev.annotationId,
    viewportId: target.anchor.viewportId,
    kind: target.kind,
    params: [...ev.geometry.params],
    style: target.style,
    colorKey: pickPeerColorKey(ev.clientId),
  });
  collabVersion.value += 1;
}

function handleCollabAnnotationEvent(ev: CollabAnnotationEvent): void {
  const curDocId = activeDrawing.value?.docId;
  const curLayout = activeLayoutName.value.normalize('NFC').trim();
  if (!curDocId) return;

  if (ev.type === 'annotation.created' || ev.type === 'annotation.updated' || ev.type === 'annotation.replied') {
    const ann = ev.annotation;
    if (locallyDeletedAnnotationIds.has(ann.annotationId)) return;
    if (ev.type === 'annotation.created' && ann.docId === curDocId && activeView.value === 'library') {
      void refreshDocumentAnnotationCount(curDocId);
    }
    if (ann.docId !== curDocId || ann.layoutName.normalize('NFC').trim() !== curLayout) return;
    if (inFlightSyncWsBuffer && inFlightSyncWsBuffer.length <= 256) {
      inFlightSyncWsBuffer.push(ev);
    }
    const existing = markupManager.get(ann.annotationId);
    if (existing && ann.itemRev < existing.itemRev) {
      return;
    }
    const activeDrag = markupManager.getActiveGripDrag();
    if (activeDrag && activeDrag.annotationId === ann.annotationId) {
      // Stash remote update without advancing local itemRev or clobbering drag preview;
      // commit keeps startItemRev to trigger 409 on concurrent geometry conflict,
      // while cancel/zero-delta flushes the stashed remote state immediately.
      const prevStashed = stashedRemoteDuringDrag.get(ann.annotationId);
      if (!prevStashed || ann.itemRev >= prevStashed.itemRev) {
        const mergedStashedReplies =
          prevStashed && ann.itemRev === prevStashed.itemRev
            ? mergeAnnotationReplies(prevStashed.replies, ann.replies)
            : ann.replies;
        stashedRemoteDuringDrag.set(ann.annotationId, {
          ...ann,
          ...(mergedStashedReplies ? { replies: mergedStashedReplies } : {}),
        });
      }
    } else {
      const anchorChanged =
        existing &&
        (existing.anchoredRevId !== ann.anchoredRevId ||
          existing.anchor.entityHandleHex !== ann.anchor.entityHandleHex ||
          existing.anchor.entityGeomHash32 !== ann.anchor.entityGeomHash32);
      const mergedReplies =
        existing && ann.itemRev === existing.itemRev
          ? mergeAnnotationReplies(existing.replies, ann.replies)
          : ann.replies;
      const merged: AnnotationItem = {
        ...(!ann.drift && !anchorChanged && existing?.drift ? { ...ann, drift: existing.drift } : ann),
        ...(mergedReplies ? { replies: mergedReplies } : {}),
      };
      markupManager.upsert(merged, false);
      if (anchorChanged) {
        void syncMarkupsAndBookmarksForActiveLayout();
      }
    }
    // Clear any remote ghost for this annotation once committed
    for (const [k, g] of Array.from(remoteGripGhostsMap.entries())) {
      if (g.annotationId === ann.annotationId) {
        remoteGripGhostsMap.delete(k);
        collabVersion.value += 1;
      }
    }
    markupVersion.value += 1;
  } else if (ev.type === 'annotation.deleted') {
    if (activeView.value === 'library') {
      void refreshDocumentAnnotationCount(curDocId);
    }
    if (ev.layoutName && ev.layoutName.normalize('NFC').trim() !== curLayout) return;
    if (inFlightSyncWsBuffer && inFlightSyncWsBuffer.length <= 256) {
      inFlightSyncWsBuffer.push(ev);
    }
    stashedRemoteDuringDrag.delete(ev.annotationId);
    for (const [k, g] of Array.from(remoteGripGhostsMap.entries())) {
      if (g.annotationId === ev.annotationId) {
        remoteGripGhostsMap.delete(k);
        collabVersion.value += 1;
      }
    }
    markupManager.remove(ev.annotationId, false);
    if (selectedMarkupId.value === ev.annotationId) {
      selectedMarkupId.value = null;
    }
    markupVersion.value += 1;
  } else if (ev.type === 'annotation.cleared') {
    if (ev.docId === curDocId && activeView.value === 'library') {
      void refreshDocumentAnnotationCount(curDocId);
    }
    if (ev.docId !== curDocId || ev.layoutName.normalize('NFC').trim() !== curLayout) return;
    const layoutName = activeLayoutName.value;
    const layoutKey = makeLayoutEpochKey(curDocId, layoutName);
    const pendingEchoes = pendingLocalClearEchoCountByLayout.get(layoutKey) ?? 0;
    if (pendingEchoes > 0) {
      // Echo of our own local Clear All (even if HTTP resolved before WS arrived):
      // handleConfirmClearAllMarkups already bumped clearEpochByLayout and cleared history.
      if (pendingEchoes === 1) pendingLocalClearEchoCountByLayout.delete(layoutKey);
      else pendingLocalClearEchoCountByLayout.set(layoutKey, pendingEchoes - 1);
      return;
    }
    if (inFlightSyncWsBuffer && inFlightSyncWsBuffer.length <= 256) {
      inFlightSyncWsBuffer.push(ev);
    }
    stashedRemoteDuringDrag.clear();
    if (remoteGripGhostsMap.size > 0) {
      remoteGripGhostsMap.clear();
      collabVersion.value += 1;
    }
    clearEpochByLayout.set(layoutKey, (clearEpochByLayout.get(layoutKey) ?? 0) + 1);
    const activeEpoch = clearEpochByLayout.get(layoutKey) ?? 0;
    // Preserve ONLY post-clear local optimistic creates belonging to the post-clear epoch.
    const pendingLocalAnns = markupManager.list(layoutName).filter((item) => {
      if (item.docId !== curDocId || !item.annotationId.startsWith('local-ann-')) return false;
      const root = getAnnotationChainRoot(item.annotationId);
      return (
        annotationChainEpoch.get(root) === activeEpoch &&
        (annotationPendingCount.get(root) ?? 0) > 0
      );
    });
    // Purge pre-clear undo/redo history cleanly before restoring post-clear creates.
    markupManager.clearLayout(layoutName);
    for (const pendingItem of pendingLocalAnns) {
      markupManager.upsert(pendingItem, false);
    }
    selectedMarkupId.value = markupManager.getSelectedId();
    markupVersion.value += 1;
  }
}

function handleCollabRevisionUploaded(ev: CollabRevisionUploadedEvent): void {
  if (closedDocIds.has(ev.docId)) return;
  void refreshRevisionsForDoc(ev.docId);
}

function initCollabClient(): void {
  if (typeof WebSocket === 'undefined') return;
  const authToken = typeof client.getAuthToken === 'function' ? client.getAuthToken() : undefined;
  const baseUrl = typeof client.getBaseUrl === 'function' ? client.getBaseUrl() : resolveDefaultBaseUrl();
  collabClient = new CollabRoomClient({
    baseUrl,
    ...(authToken ? { authToken } : {}),
    user: {
      sub: reviewerSub.value,
      displayName: reviewerName.value,
    },
    onStateChange: (st) => {
      collabConnectionState.value = st;
    },
    onPresenceChange: handleCollabPresenceChange,
    onCursorMove: handleCollabCursorMove,
    onGripDrag: handleCollabGripDrag,
    onAnnotationEvent: handleCollabAnnotationEvent,
    onRevisionUploaded: handleCollabRevisionUploaded,
    onResyncRequired: () => {
      void syncMarkupsAndBookmarksForActiveLayout();
      if (activeView.value === 'library' && activeDocId.value) {
        refreshDocumentAnnotationCount(activeDocId.value, true);
      }
    },
  });
}

async function openDrawingById(docId: string, revId?: string, rethrow = false): Promise<void> {
  if (!docId || client.isDisposed()) return;
  const reqId = ++loadRequestSeq;
  const sessionEpoch = embedSessionEpoch;
  const startViewNavSeq = viewNavSeq;
  errorMessage.value = null;
  startLoadingForRequest(reqId, DEFAULT_LOADING_TITLE);
  try {
    const detail = await client.getDrawing(docId, revId);
    if (
      reqId !== loadRequestSeq ||
      sessionEpoch !== embedSessionEpoch ||
      componentUnmounted ||
      client.isDisposed()
    ) {
      return;
    }
    closedDocIds.delete(detail.docId);
    upsertDrawing(detail);
    void refreshRevisionsForDoc(detail.docId);
    if (viewNavSeq === startViewNavSeq) {
      activeView.value = 'workbench';
    } else if (activeView.value === 'library') {
      enqueueSessionAnnotationCountRefreshes();
    }
    const initialLayout =
      detail.layouts.find((l) => !l.isPaper) ?? detail.layouts[0] ?? null;
    if (initialLayout) {
      await activateDrawingLayout(
        detail,
        initialLayout,
        reqId,
        true,
        detail.title ? `正在加载图纸：${detail.title}` : DEFAULT_LOADING_TITLE,
      );
    }
  } catch (err) {
    if (reqId === loadRequestSeq && sessionEpoch === embedSessionEpoch) {
      if (isUnauthorizedHttpError(err) && handleStandaloneBearerUnauthorized()) {
        return;
      }
      errorMessage.value = err instanceof Error ? err.message : String(err);
    }
    if (rethrow) throw err;
  } finally {
    if (reqId === loadRequestSeq && sessionEpoch === embedSessionEpoch) {
      clearLoadingProgress();
    }
  }
}

onMounted(() => {
  applyThemeToDocument();
  void refreshDiagnostics();

  if (canvasRef.value) {
    try {
      viewer = new XCadViewer(canvasRef.value, {
        client,
        theme: resolvedTheme.value,
        showLineweight: showLineweight.value,
        lineweightScale: lineweightScale.value,
        showText: showText.value,
        preserveDrawingBuffer: true,
        onPointerMove: (coords) => {
          isPointerInCanvas = true;
          pointerTelemetryCoalescer.schedule(coords);
        },
        onSnapResult: (hit) => {
          const reg = registrationWizard.value;
          if (reg?.active && (reg.step === 'B1' || reg.step === 'B2')) {
            return;
          }
          if (!isSnapPickingContextActive.value) {
            if (activeSnapResult.value !== null) {
              activeSnapResult.value = null;
              redrawSnapOverlay();
            }
            return;
          }
          activeSnapResult.value = hit;
          redrawSnapOverlay();
        },
        onCompareOverlayStateChange: (state) => {
          syncCompareOverlayState(state);
        },
        onLayoutMetadataRefreshed: (detail, layout) => {
          handleLayoutMetadataRefreshed(detail, layout);
        },
        onCameraChange: (pct) => {
          zoomPercent.value = pct;
          syncCameraSnapshot();
        },
        onToolChange: (tool) => {
          activeTool.value = tool;
        },
        onWindowZoomChange: (rect) => {
          windowZoomRect.value = rect;
        },
        onTileProgress: (progress) => {
          tileProgress.value = { ...progress };
          if (
            progress.totalTiles > 0 &&
            progress.mountedTiles === progress.totalTiles &&
            activeSceneKey.value &&
            !completedThumbnailScenes.has(activeSceneKey.value)
          ) {
            completedThumbnailScenes.add(activeSceneKey.value);
            void refreshSceneThumbnail(activeSceneKey.value);
          }
        },
      });
      viewer.setSnapEnabled(snapEnabled.value);
      viewer.setSnapMask(snapMask.value);
      viewer.setSnapAperturePx(snapAperturePx.value);
    } catch (err) {
      webglError.value = err instanceof Error ? err.message : String(err);
    }
  }

  window.addEventListener('keydown', handleWindowKeyDown);
  window.addEventListener('blur', handleWindowBlur);
  window.addEventListener('pointerdown', handleWindowPointerDownCapture, true);
  window.addEventListener('pointerdown', handleWindowPointerDown);
  window.addEventListener('storage', handleStorageSync);
  window.addEventListener('resize', handleWindowResize);
  document.addEventListener('fullscreenchange', handleFullscreenChange);

  void markupManager
    .ensureReady()
    .then(() => {
      markupVersion.value += 1;
    })
    .catch(() => {
      // WASM markup engine falls back gracefully in non-WASM unit test environments.
    });

  standaloneSsoEligible.value = isStandaloneSsoEligible();
  let callerToken =
    typeof client.getAuthToken === 'function' ? client.getAuthToken()?.trim() ?? '' : '';
  if (standaloneSsoEligible.value) {
    const hashOutcome = consumeStandaloneSsoHash();
    if (hashOutcome.kind === 'token') {
      if (typeof client.setAuthToken === 'function') {
        client.setAuthToken(hashOutcome.token);
      }
      callerToken = hashOutcome.token;
      standaloneSsoTokenLoadedOnMount = true;
      ssoStatus.value = null;
    } else if (hashOutcome.kind === 'error') {
      if (typeof client.setAuthToken === 'function') {
        client.setAuthToken(undefined);
      }
      callerToken = '';
      standaloneSsoTokenLoadedOnMount = false;
      ssoStatus.value = { kind: 'error', reason: hashOutcome.reason };
    } else if (!callerToken) {
      const storedToken = readStoredSsoToken();
      if (storedToken) {
        if (typeof client.setAuthToken === 'function') {
          client.setAuthToken(storedToken);
        }
        callerToken = storedToken;
        standaloneSsoTokenLoadedOnMount = true;
      }
    }
  }

  const callerIdentity =
    typeof client.getUserIdentity === 'function' ? client.getUserIdentity() : {};
  callerConfiguredIdentityOnMount = Boolean(
    callerToken ||
      callerIdentity.userSub?.trim() ||
      callerIdentity.userName?.trim(),
  );
  if (!callerConfiguredIdentityOnMount && ssoStatus.value === null) {
    ensureOpenDemoIdentitySlot();
  } else {
    reviewerAvatarText.value = null;
    if (callerIdentity.userSub?.trim()) {
      reviewerSub.value = callerIdentity.userSub.trim();
    }
    if (callerIdentity.userName?.trim()) {
      reviewerName.value = callerIdentity.userName.trim();
      stampCustomAuthor.value = callerIdentity.userName.trim();
    }
  }

  const initialSearchParams =
    typeof window !== 'undefined' && window.location?.search
      ? new URLSearchParams(window.location.search)
      : null;
  const initialDocId = initialSearchParams?.get('docId')?.trim() || '';
  const initialRevId = initialSearchParams?.get('revId')?.trim() || undefined;
  let initialContentLoadStarted = false;

  const triggerInitialContentLoadIfNeeded = () => {
    if (initialContentLoadStarted || componentUnmounted || client.isDisposed()) return;
    initialContentLoadStarted = true;
    if (activeView.value === 'library') {
      void refreshLibraryDrawings();
    } else if (initialDocId) {
      void openDrawingById(initialDocId, initialRevId);
    }
  };

  const bootstrapSessionAndEmbed = async () => {
    let policyVerified = false;
    if (typeof client.getEmbedConfig === 'function') {
      try {
        const embedCfg = await client.getEmbedConfig();
        if (!componentUnmounted && !client.isDisposed()) {
          policyVerified = true;
          authMode.value = embedCfg.authMode;
          ssoConfig.value = {
            ssoMode: embedCfg.ssoMode ?? null,
            ssoLoginUrl: embedCfg.ssoLoginUrl ?? null,
            ssoLogoutUrl: embedCfg.ssoLogoutUrl ?? null,
          };
          if (embedCfg.authMode === 'bearer') {
            releaseOpenDemoIdentitySlot();
            sessionCapabilities.value = new Set();
          } else if (ssoStatus.value !== null) {
            ssoStatus.value = null;
            if (!callerConfiguredIdentityOnMount) {
              ensureOpenDemoIdentitySlot();
            }
            triggerInitialContentLoadIfNeeded();
          }
          if (embedCfg.watermarkEnforced) {
            watermarkEnforced.value = true;
            watermarkEnabled.value = true;
          }
          embedAllowedOrigins.value = [...embedCfg.embedAllowedOrigins];
          syncWatermarkOverlay();
        }
      } catch {
        // Optional in isolated unit tests; do not trust unverified open fallback if both fail.
      }
    }

    if (
      standaloneSsoEligible.value &&
      authMode.value === 'bearer' &&
      (ssoStatus.value?.kind === 'error' || ssoStatus.value?.kind === 'logged-out')
    ) {
      if (policyVerified && !componentUnmounted && !client.isDisposed()) {
        initOrUpdateEmbedBridge();
      }
      return;
    }

    try {
      const session = await client.getSession();
      if (componentUnmounted || client.isDisposed()) return;
      policyVerified = true;
      applySessionMetadata(session);
      if (authMode.value === 'open' && ssoStatus.value !== null) {
        ssoStatus.value = null;
        triggerInitialContentLoadIfNeeded();
      } else if (standaloneSsoEligible.value && authMode.value === 'bearer') {
        hasStandaloneSsoSession.value = Boolean(
          standaloneSsoTokenLoadedOnMount || readStoredSsoToken(),
        );
        ssoStatus.value = null;
        if (activeView.value === 'library' && !libraryLoading.value && libraryLoadError.value) {
          void refreshLibraryDrawings();
        } else if (
          activeView.value === 'workbench' &&
          initialDocId &&
          activeDocId.value !== initialDocId &&
          !isLoadingDrawing.value
        ) {
          void openDrawingById(initialDocId, initialRevId);
        }
      }
      if (!collabClient) {
        initCollabClient();
      } else {
        collabClient.updateIdentity({
          sub: reviewerSub.value,
          displayName: reviewerName.value,
        });
      }
      if (activeDocId.value) {
        collabClient?.connect(activeDocId.value, activeLayoutName.value);
      }
    } catch (err) {
      if (componentUnmounted || client.isDisposed()) return;
      if (standaloneSsoEligible.value && authMode.value === 'bearer') {
        const hasConfiguredAuthToken = Boolean(
          standaloneSsoTokenLoadedOnMount ||
            readStoredSsoToken() ||
            (typeof client.getAuthToken === 'function' ? client.getAuthToken()?.trim() : ''),
        );
        if (isUnauthorizedHttpError(err) || !hasConfiguredAuthToken) {
          handleStandaloneBearerUnauthorized();
        } else {
          hasStandaloneSsoSession.value = Boolean(
            standaloneSsoTokenLoadedOnMount || readStoredSsoToken(),
          );
          errorMessage.value = err instanceof Error ? err.message : String(err);
        }
      } else {
        // Session endpoint is optional in isolated unit tests or pre-token Bearer iframe bootstrap.
        if (!collabClient) {
          initCollabClient();
        }
        if (activeDocId.value) {
          collabClient?.connect(activeDocId.value, activeLayoutName.value);
        }
      }
    }

    // Security: Only start XCadEmbedBridge after server embed/session policy has been verified.
    if (policyVerified && !componentUnmounted && !client.isDisposed()) {
      initOrUpdateEmbedBridge();
    }
  };
  void bootstrapSessionAndEmbed();

  if (ssoStatus.value === null) {
    triggerInitialContentLoadIfNeeded();
  }
});

watch(
  [activeDocId, activeLayoutName, activeRevId],
  ([docId, layoutName, revId], [prevDocId, prevLayoutName, prevRevId]) => {
    if (docId === prevDocId && layoutName === prevLayoutName && revId === prevRevId) {
      return;
    }
    clearMarkupDraft();
    // Never flush an inline leader draft after switching scenes or revisions; discard cleanly to avoid cross-scene POSTs.
    cancelInlineMarkupEditor(false);
    const activeDragSwitch = markupManager.getActiveGripDrag();
    if (markupManager.cancelGripDrag()) {
      markupGripPointerId = null;
      if (activeDragSwitch) {
        const serverId = resolveAnnotationServerId(activeDragSwitch.annotationId);
        if (!serverId.startsWith('local-ann-')) {
          collabClient?.sendGripDrag(serverId, { params: [] }, false);
        }
      }
    }
    stashedRemoteDuringDrag.clear();
    locallyDeletedAnnotationIds.clear();
    deferredSyncAfterDrag = false;
    cancelDriftPendingPoll();
    driftPollAttempts = 0;
    conflictBanner.value = null;
    if (docId !== prevDocId || layoutName !== prevLayoutName) {
      remoteCursorsMap.clear();
      remoteGripGhostsMap.clear();
      collabVersion.value += 1;
    }
    markupSyncSeq += 1;
    markupSyncInFlight.value = false;
    markupManager.setActiveSceneScope(docId ? `${docId}:${revId}:${layoutName}` : '__empty__');
    // Immediately clear stale items from previous drawing/layout/revision before async load resolves.
    markupManager.replaceAll([]);
    selectedMarkupId.value = null;
    markupVersion.value += 1;
    if (docId !== prevDocId) {
      bookmarkManager.clear();
      bookmarkVersion.value += 1;
      if (docId) {
        void refreshRevisionsForDoc(docId);
      }
    }
    if (docId) {
      if (!collabClient) {
        initCollabClient();
      }
      if (docId !== prevDocId || layoutName !== prevLayoutName) {
        collabClient?.connect(docId, layoutName);
      }
      void syncMarkupsAndBookmarksForActiveLayout();
    } else {
      collabClient?.disconnect();
    }
  },
);

watch(
  [
    watermarkEnabled,
    watermarkEnforced,
    watermarkOpacity,
    watermarkAngleDeg,
    resolvedTheme,
    reviewerName,
    reviewerRoleLabel,
    activeDocId,
    activeRevId,
    cameraVersion,
  ],
  () => {
    syncWatermarkOverlay();
  },
);

onUnmounted(() => {
  componentUnmounted = true;
  releaseOpenDemoIdentitySlot();
  loadRequestSeq += 1;
  libraryFetchSeq += 1;
  searchRequestSeq += 1;
  annotationCountQueue.length = 0;
  annotationCountQueuedSet.clear();
  annotationCountPendingByDocId.clear();
  annotationCountActiveSeqByDocId.clear();
  clearMeasureNotice();
  clearMarkupTransientHint();
  cancelPointerTelemetryRaf();
  cancelDeferredDisplacedRestore();
  cancelDriftPendingPoll();
  embedBridge?.dispose();
  embedBridge = null;
  collabClient?.dispose();
  collabClient = null;
  snapshotBlobCache.dispose();
  clearAllPersistedThumbnails();
  markupManager.dispose();
  window.removeEventListener('keydown', handleWindowKeyDown);
  window.removeEventListener('blur', handleWindowBlur);
  window.removeEventListener('pointerdown', handleWindowPointerDownCapture, true);
  window.removeEventListener('pointerdown', handleWindowPointerDown);
  window.removeEventListener('storage', handleStorageSync);
  window.removeEventListener('resize', handleWindowResize);
  document.removeEventListener('fullscreenchange', handleFullscreenChange);

  viewer?.dispose();
  viewer = null;
  fallbackSearchBridge?.dispose();
  fallbackSearchBridge = null;
  thumbCanvas = null;

  if (ownedClient) {
    client.dispose();
  }
});
</script>

<template>
  <div
    class="workbench-root relative w-full h-full overflow-hidden bg-background text-foreground select-none"
    @dragenter.prevent="handleDragEnter"
    @dragover.prevent
    @dragleave="handleDragLeave"
    @drop.prevent="handleFileDrop"
  >
    <input
      ref="fileInputRef"
      type="file"
      multiple
      class="visually-hidden"
      accept=".dwg,.dxf,.dws,.dwt,.png,.jpg,.jpeg,.bmp,.gif,*"
      aria-label="选择 DWG、DXF、DWS、DWT 图纸或关联光栅图片"
      data-testid="file-input"
      @change="handleFileInputChange"
      @cancel="pendingCompareFileOpen = false"
    />
    <input
      ref="revisionFileInputRef"
      type="file"
      multiple
      class="visually-hidden"
      accept=".dwg,.dxf,.dws,.dwt,.png,.jpg,.jpeg,.bmp,.gif,*"
      aria-label="上传当前图纸的新版本文件"
      data-testid="revision-file-input"
      @change="handleRevisionFileChange"
    />

    <input
      ref="companionFileInputRef"
      type="file"
      multiple
      class="visually-hidden"
      accept=".png,.jpg,.jpeg,.bmp,.gif"
      aria-label="补传图纸缺失的关联光栅图片"
      data-testid="companion-file-input"
      @change="handleCompanionFileChange"
    />

    <!-- Full-bleed WebGL2 CAD Canvas -->
    <main
      class="relative w-full h-full"
      :class="workbenchCanvasCursorClass"
      :inert="activeView !== 'workbench' || undefined"
    >
      <canvas
        ref="canvasRef"
        class="cad-canvas block w-full h-full touch-none"
        :class="workbenchCanvasCursorClass"
        data-testid="cad-canvas"
        @pointerdown.capture="handleCanvasPointerDownCapture"
        @pointerdown="handleCanvasPointerDown"
        @pointermove="handleCanvasPointerMove"
        @pointerup="handleCanvasPointerUp"
        @pointercancel="handleCanvasPointerCancel"
        @lostpointercapture="handleCanvasPointerCancel"
        @contextmenu="handleCanvasContextMenu"
        @pointerleave="handleCanvasPointerLeave"
        @click="handleCanvasClick"
        @dblclick="handleCanvasDoubleClick"
      ></canvas>

      <!-- Precision Measurement Geometry, Draggable Callout & Anchored 2-Point Scale Popover (M3c / PR 1) -->
      <MeasureCanvasOverlay
        :camera="viewer && !viewer.isDisposed() ? viewer.getCamera() : null"
        :camera-version="cameraVersion"
        :items="activeMeasureItems"
        :selected-id="selectedMeasureId"
        :draft="measureDraftOverlay"
        :two-point-popover="activeView === 'workbench' ? twoPointScalePopoverProp : null"
        :get-viewport-clip-polygon="getViewportClipPolygonRte"
        @select="handleSelectMeasureCallout"
        @update:callout-offset="handleUpdateCalloutOffset"
        @confirm-two-point-scale="handleApplyTwoPointCalibration"
        @cancel-two-point-scale="handleCancelTwoPointScalePopover"
      />

      <!-- Parametric 16-Kind Vector Markup, Blue Grips & Real-Time Collab Overlay (M4b/M4c) -->
      <MarkupCanvasOverlay
        ref="markupOverlayRef"
        :camera="viewer && !viewer.isDisposed() ? viewer.getCamera() : null"
        :camera-version="cameraVersion"
        :manager="markupManager"
        :items="activeMarkupItems"
        :selected-id="selectedMarkupId"
        :visible="markupsVisible"
        :draft="markupDraftOverlay"
        :markup-version="markupVersion"
        :inline-editor="activeView === 'workbench' ? inlineMarkupOverlayProp : null"
        :get-viewport-clip-polygon-wcs="getViewportClipPolygonWcs"
        :remote-cursors="remoteCursorsList"
        :remote-grip-ghosts="remoteGripGhostsList"
        :collab-version="collabVersion"
        @update:inline-text="handleUpdateInlineMarkupText"
        @commit-inline-text="handleCommitInlineMarkupText"
        @cancel-inline-text="cancelInlineMarkupEditor(false, { restoreReviewStage2: true })"
      />

      <!-- Oriented CHR0 Search Highlight 2D Overlay Canvas -->
      <canvas
        ref="searchOverlayCanvasRef"
        class="absolute inset-0 w-full h-full pointer-events-none z-[12]"
        :data-highlight-count="highlightDrawCount"
        data-testid="search-highlight-canvas"
        aria-hidden="true"
      ></canvas>

      <!-- 7-Level WASM OSnap Reticle 2D Overlay Canvas (M3b) -->
      <canvas
        ref="snapOverlayCanvasRef"
        class="absolute inset-0 w-full h-full pointer-events-none z-[13]"
        :data-snap-picking-active="isSnapPickingContextActive ? 'true' : 'false'"
        :data-snap-kind="activeSnapResult?.kind ?? ''"
        :data-snap-x="activeSnapResult ? activeSnapResult.x.toFixed(4) : ''"
        :data-snap-y="activeSnapResult ? activeSnapResult.y.toFixed(4) : ''"
        :data-snap-base="snapBasePoint ? `${snapBasePoint.x.toFixed(2)},${snapBasePoint.y.toFixed(2)}` : ''"
        data-testid="snap-reticle-canvas"
        aria-hidden="true"
      ></canvas>

      <!-- 2-Point Registration Anchor 2D Overlay Canvas (M3d) -->
      <canvas
        ref="registrationOverlayCanvasRef"
        class="absolute inset-0 w-full h-full pointer-events-none z-[14]"
        :data-reg-step="registrationWizard?.active ? registrationWizard.step : ''"
        data-testid="compare-reg-canvas"
        aria-hidden="true"
      ></canvas>

      <!-- B-17 Dynamic Diagonal Anti-Screenshot Watermark 2D Overlay Canvas (M4d) -->
      <canvas
        ref="watermarkOverlayCanvasRef"
        class="absolute inset-0 w-full h-full pointer-events-none z-[15]"
        :data-watermark-enabled="watermarkEnforced || watermarkEnabled ? 'true' : 'false'"
        :data-watermark-enforced="watermarkEnforced ? 'true' : 'false'"
        data-testid="watermark-overlay-canvas"
        aria-hidden="true"
      ></canvas>

      <!-- Print Window Crop Drag Selection Overlay (M4d) -->
      <div
        v-if="printCropRect"
        class="fixed pointer-events-none z-[16] border border-dashed border-accent bg-surface opacity-45"
        :style="{
          left: `${printCropRect.x}px`,
          top: `${printCropRect.y}px`,
          width: `${printCropRect.width}px`,
          height: `${printCropRect.height}px`,
        }"
        data-testid="print-crop-selection"
        aria-hidden="true"
      ></div>

      <!-- Split Curtain Drag Handle (M3d Diff Mode) -->
      <CompareCurtainHandle
        v-if="activeView === 'workbench' && compareMode === 'diff' && diffCurtainEnabled"
        :curtain-x="diffCurtainX"
        @update:curtain-x="handleUpdateDiffCurtainX"
      />

      <!-- Window-zoom selection overlay -->
      <div
        v-if="windowZoomRect"
        class="fixed pointer-events-none z-[15] border border-dashed border-accent bg-surface opacity-45"
        :style="{
          left: `${windowZoomRect.x}px`,
          top: `${windowZoomRect.y}px`,
          width: `${windowZoomRect.width}px`,
          height: `${windowZoomRect.height}px`,
        }"
        aria-hidden="true"
      ></div>

      <!-- Centered frosted-glass loading progress card across cold-load, uncached drawing open, and layout/revision switches -->
      <WorkbenchLoadingCard
        v-if="activeView === 'workbench' && isLoadingDrawing"
        :data-testid="!hasActiveDrawing ? 'loading-indicator' : 'workbench-loading-card'"
        :title="loadingStageTitle"
        :percent="loadingProgressPct"
        :stage-caption="loadingStageCaption"
        :telemetry-text="loadingTelemetryText"
      />

      <!-- Subtle empty-state onboarding capsule when no drawing is open -->
      <div
        v-if="activeView === 'workbench' && !hasActiveDrawing && !isLoadingDrawing && !showStandaloneSsoGate"
        class="fixed top-1/2 left-1/2 -translate-x-1/2 -translate-y-1/2 z-[15] flex flex-col items-center gap-3 px-6 py-5 max-w-[calc(100vw-32px)] text-center bg-surface backdrop-blur-md border border-border rounded-lg shadow-window"
        data-testid="empty-prompt"
      >
        <XCadLogo variant="stacked" :size="52" />
        <div class="flex flex-col items-center gap-1">
          <p class="m-0 text-section font-medium text-foreground">添加 DWG、DXF、DWS 或 DWT 图纸开始审阅</p>
          <p class="m-0 text-body text-text-secondary">
            支持多图批量拖入、关联光栅配图、渐进瓦片加载与全文文字检索
          </p>
          <p v-if="webglError" class="m-0 text-meta text-status-warning" data-testid="webgl-warning">
            WebGL2 不可用：{{ webglError }}
          </p>
        </div>
        <div class="flex items-center gap-2">
          <Button
            v-if="canUploadDrawing"
            variant="primary"
            size="lg"
            data-testid="empty-open-btn"
            @click="handleOpenUploadDialog"
          >
            <RiAddLine class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
            <span>添加图纸</span>
          </Button>
          <Button
            variant="outline"
            size="lg"
            data-testid="empty-library-btn"
            @click="handleSetActiveView('library')"
          >
            <RiFileList2Line class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
            <span>前往图纸库</span>
          </Button>
        </div>
      </div>

    </main>

    <!-- Drag-and-drop overlay (works above both Workbench & Drawing Library) -->
    <div
      v-if="isDragOver"
      class="fixed inset-3 z-[45] flex items-center justify-center bg-surface opacity-95 border-2 border-dashed border-accent rounded-lg pointer-events-none"
      data-testid="drop-overlay"
      aria-hidden="true"
    >
      <div class="inline-flex items-center gap-2 px-4 py-3 border border-border rounded-md bg-surface-elevated text-foreground shadow-window">
        <RiFolderOpenLine class="w-[18px] h-[18px] shrink-0" aria-hidden="true" />
        <span class="text-section font-medium">
          {{
            activeView === 'library'
              ? '释放文件以加入添加图纸上传队列'
              : '释放文件以打开图纸或绑定关联光栅图'
          }}
        </span>
      </div>
    </div>

    <!-- v2.0.0 Single-Row Dual-View Floating Topbar -->
    <AppTopbar
      :active-view="activeView"
      :active-drawing-title="activeDrawing?.title ?? null"
      :active-drawing-rev-no="activeDrawing?.revNo ?? null"
      :layout-panel-open="layoutPanelOpen"
      :layer-panel-open="layerPanelOpen"
      :compare-active="comparePanelOpen || compareMode !== 'none'"
      :compare-panel-open="comparePanelOpen"
      :print-active="printDialogOpen || printCropActive"
      :settings-open="settingsOpen"
      :has-display-override="hasActiveDrawing && (!showText || viewRotationDeg !== 0)"
      :show-workbench-tools="hasActiveDrawing"
      :enable-legacy-compare="legacyTopbarFeatures.compare"
      :enable-legacy-revision-menu="legacyTopbarFeatures.revisions"
      :auth-mode="authMode"
      :user-name="reviewerName"
      :avatar-text="reviewerAvatarText"
      :role-label="reviewerRoleLabel"
      :peer-count="collabPeers.length"
      :connection-state="collabConnectionState"
      :in-collab-room="activeView === 'workbench' && hasActiveDrawing"
      :identity-open="identityPopoverOpen"
      :can-upload-drawing="canUploadDrawing"
      :can-export-drawing="canExportDrawing"
      :can-sso-logout="hasStandaloneSsoSession"
      @update:active-view="handleSetActiveView"
      @update:identity-open="handleUpdateIdentityPopoverOpen"
      @toggle-layouts="handleToggleLayoutPanel"
      @toggle-layers="handleToggleLayerPanel"
      @toggle-compare="handleToggleComparePanel"
      @open-print="handleOpenPrintDialog"
      @open-settings="openDisplaySettings"
      @add-drawing="handleOpenUploadDialog"
      @logout="handleStandaloneSsoLogout"
    >
      <template v-if="legacyTopbarFeatures.revisions" #revision-badge>
        <RevisionHistoryPopover
          v-if="activeDrawing"
          compact
          :open="revisionHistoryOpen"
          :revisions="activeDocRevisions"
          :active-rev-id="activeDrawing.revId"
          :active-rev-no="activeDrawing.revNo"
          :can-write="canUploadDrawing"
          :loading="revisionListLoading"
          @update:open="
            revisionHistoryOpen = $event;
            if ($event && activeDrawing) void refreshRevisionsForDoc(activeDrawing.docId);
          "
          @select-revision="handleSelectRevision"
          @upload-revision="triggerRevisionUpload"
          @compare-with-previous="handleCompareWithPreviousRevision"
        />
      </template>
    </AppTopbar>

    <!-- Standalone Bearer Enterprise IAM SSO Status / Retry Gate -->
    <div
      v-if="showStandaloneSsoGate && standaloneSsoGateCopy"
      class="fixed top-1/2 left-1/2 -translate-x-1/2 -translate-y-1/2 z-[35] w-[min(400px,calc(100vw-32px))] px-6 py-5 bg-surface-elevated backdrop-blur-lg border border-border rounded-lg shadow-window flex flex-col items-center gap-3 text-center"
      role="status"
      aria-live="polite"
      data-testid="standalone-sso-gate"
    >
      <RiShieldKeyholeLine class="w-6 h-6 text-focus-accent shrink-0" aria-hidden="true" />
      <div class="flex flex-col items-center gap-1">
        <p class="m-0 text-section font-medium text-foreground">
          {{ standaloneSsoGateCopy.title }}
        </p>
        <p class="m-0 text-body font-normal text-text-secondary">
          {{ standaloneSsoGateCopy.detail }}
        </p>
      </div>
      <Button
        v-if="ssoConfig.ssoLoginUrl"
        variant="primary"
        size="lg"
        data-testid="btn-sso-retry"
        @click="handleRetryStandaloneSso"
      >
        重新单点登录
      </Button>
    </div>

    <!-- v2.0.0 Full Drawing Library Workspace (PR 2: Grid/List + Search + Pagination) -->
    <DrawingLibraryView
      v-if="activeView === 'library'"
      :key="embedSessionKey"
      :items="libraryItems"
      :loading="libraryLoading"
      :load-error="libraryLoadError"
      :has-cached-server-items="serverDrawingSummaries.length > 0"
      :opening-doc-id="libraryOpeningDocId"
      :unsaved-doc-ids="libraryUnsavedDocIds"
      :delete-drawing="handleDeleteDrawingFromLibrary"
      :can-upload-drawing="canUploadDrawing"
      :can-delete-drawing="canDeleteDrawing"
      @open-drawing="handleOpenDrawingFromLibrary"
      @close-drawing="closeDrawing"
      @update-version="handleOpenUpdateVersionDialog"
      @upload-companion="triggerCompanionUpload"
      @open-upload="handleOpenUploadDialog"
      @refresh="refreshLibraryDrawings"
    />

    <!-- v2.0.0 Add Drawing / Update Version Modal Dialog (Stitch v2) -->
    <UploadDrawingDialog
      :open="uploadDialogOpen"
      :target-drawing="uploadTargetDrawing"
      :upload-file="handleUploadSingleFromDialog"
      :upload-companion-images="handleUploadCompanionFromDialog"
      :generate-thumbnail="generateAndPersistDrawingThumbnail"
      :discard-staged-drawing="handleDiscardStagedDrawing"
      :discard-staged-revision="handleDiscardStagedRevision"
      :initial-files="pendingUploadDialogFiles"
      :source-view="activeView"
      @close="
        uploadDialogOpen = false;
        uploadTargetDrawing = null;
        pendingUploadDialogFiles = [];
      "
      @consumed-initial-files="pendingUploadDialogFiles = []"
      @confirm="handleConfirmUploadedDrawings"
    />

    <!-- Stage-2 Missing Companion Raster Images Action Banner -->
    <div
      v-if="activeView === 'workbench' && activeDrawing && activeMissingImages.length > 0"
      class="fixed top-[var(--xcad-topbar-offset,60px)] left-1/2 -translate-x-1/2 z-[25] inline-flex items-center gap-2 max-w-[min(520px,calc(100vw-24px))] px-2.5 py-1.5 bg-surface-elevated border border-status-warning rounded-md shadow-capsule"
      role="status"
      data-testid="missing-images-banner"
    >
      <RiImageAddLine class="w-[15px] h-[15px] text-status-warning shrink-0" aria-hidden="true" />
      <span class="text-control text-foreground truncate">
        缺失 {{ activeMissingImages.length }} 张关联光栅图（{{ activeMissingImages.slice(0, 2).join('、') }}）
      </span>
      <Button
        v-if="canUploadDrawing"
        variant="outline"
        size="sm"
        class="min-h-6 px-2 py-0.5 bg-surface-hover font-medium hover:bg-accent hover:text-accent-foreground"
        data-testid="btn-upload-missing-images"
        @click="triggerCompanionUpload(activeDrawing.docId)"
      >
        补传配图
      </Button>
    </div>

    <!-- Contextual Drawing Compare & Multi-Overlay Sub-Toolbar (M3d) -->
    <CompareSubToolbar
      v-if="activeView === 'workbench' && (compareMode !== 'none' || registrationWizard?.active) && !measureActive && !markupActive"
      :mode="compareMode"
      :visibility="diffVisibility"
      :curtain-enabled="diffCurtainEnabled"
      :hotspot-count="diffHotspots.length"
      :active-hotspot-index="activeHotspotIndex"
      :overlay-sheet-count="overlaySheets.length"
      :tiles-syncing="compareTilesSyncing"
      :registration="registrationWizard"
      @toggle-added="handleToggleDiffVisChannel('added')"
      @toggle-removed="handleToggleDiffVisChannel('removed')"
      @toggle-unchanged="handleToggleDiffVisChannel('unchanged')"
      @toggle-curtain="handleUpdateDiffCurtainEnabled(!diffCurtainEnabled)"
      @prev-hotspot="handleStepDiffHotspot(-1)"
      @next-hotspot="handleStepDiffHotspot(1)"
      @undo-registration-step="undoRegistrationStep"
      @cancel-registration="cancelRegistrationWizard"
      @exit="handleExitCompareOverlay"
    />

    <!-- Non-blocking Measurement Notice Toast -->
    <div
      v-if="activeView === 'workbench' && measureNotice && !errorMessage"
      class="fixed top-[calc(var(--xcad-topbar-offset,60px)+46px)] left-1/2 -translate-x-1/2 z-[32] flex items-center gap-2 max-w-[min(520px,calc(100vw-24px))] px-3 py-1.5 bg-surface-elevated border border-status-warning rounded-md shadow-capsule"
      role="status"
      aria-live="polite"
      data-testid="measure-notice-banner"
    >
      <RiErrorWarningLine class="w-[14px] h-[14px] text-status-warning shrink-0" aria-hidden="true" />
      <span class="text-control text-foreground">{{ measureNotice }}</span>
      <IconButton
        label="关闭测量提示"
        class="min-w-6 min-h-6"
        data-testid="measure-notice-dismiss"
        @click="clearMeasureNotice"
      >
        <RiCloseLine class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
      </IconButton>
    </div>

    <!-- Non-modal 409 Conflict Resolution Banner (M4c) -->
    <div
      v-if="activeView === 'workbench' && conflictBanner"
      class="fixed top-[var(--xcad-topbar-offset,60px)] left-1/2 -translate-x-1/2 z-[36] flex flex-wrap items-center gap-2 max-w-[min(640px,calc(100vw-24px))] px-3 py-2 bg-surface-elevated border border-status-warning rounded-md shadow-window"
      role="alert"
      aria-live="assertive"
      data-testid="conflict-banner"
    >
      <RiErrorWarningLine class="w-[15px] h-[15px] text-status-warning shrink-0" aria-hidden="true" />
      <div class="flex flex-col min-w-0 flex-1">
        <span class="text-control font-medium text-foreground">{{ conflictBanner.message }}</span>
        <span v-if="!conflictBanner.deleted" class="text-meta text-text-secondary">
          远端最新：{{ conflictBanner.remoteSummary }} · 本地提交：{{ conflictBanner.localSummary }}
        </span>
      </div>
      <div class="flex items-center gap-1.5 shrink-0">
        <Button
          v-if="!conflictBanner.deleted"
          variant="outline"
          size="sm"
          data-testid="btn-conflict-keep-remote"
          @click="handleConflictKeepRemote"
        >
          保留对方修改
        </Button>
        <Button
          v-if="!conflictBanner.deleted && conflictBanner.pendingAction"
          variant="primary"
          size="sm"
          data-testid="btn-conflict-overwrite-local"
          @click="handleConflictOverwriteLocal"
        >
          以我的修改覆盖重试
        </Button>
        <IconButton
          label="关闭冲突提示"
          class="min-w-6 min-h-6"
          data-testid="btn-conflict-dismiss"
          @click="handleDismissConflictBanner"
        >
          <RiCloseLine class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
        </IconButton>
      </div>
    </div>

    <!-- Non-blocking Error Notification Toast -->
    <div
      v-if="errorMessage"
      class="fixed top-[var(--xcad-topbar-offset,60px)] left-1/2 -translate-x-1/2 z-[35] flex items-center gap-2 max-w-[min(560px,calc(100vw-24px))] px-3 py-2 bg-surface-elevated border border-status-danger rounded-md shadow-window"
      role="alert"
      aria-live="assertive"
      data-testid="error-banner"
    >
      <RiErrorWarningLine class="w-[15px] h-[15px] text-status-danger shrink-0" aria-hidden="true" />
      <span class="text-control text-foreground break-words">{{ errorMessage }}</span>
      <IconButton
        label="关闭错误提示"
        class="min-w-6 min-h-6"
        data-testid="error-dismiss"
        @click="errorMessage = null"
      >
        <RiCloseLine class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
      </IconButton>
    </div>

    <!-- v2.0.0 Left Floating Vertical Tool Rail (8 core entries) -->
    <AppLeftToolRail
      v-if="activeView === 'workbench' && hasActiveDrawing"
      :is-fullscreen="isFullscreen"
      :active-tool="activeTool"
      :measure-active="measureActive"
      :markup-active="markupActive"
      :capture-mode-active="printCropActive || Boolean(registrationWizard?.active)"
      :search-panel-open="searchPanelOpen"
      :bookmark-panel-open="bookmarkPanelOpen"
      @toggle-fullscreen="handleToggleFullscreen"
      @fit-extents="handleFitExtents"
      @toggle-zoom-window="handleToggleZoomWindow"
      @select-pan="handleSelectPanMode"
      @toggle-measure="handleToggleMeasureMode"
      @toggle-markup="handleToggleMarkupMode"
      @toggle-search="handleToggleSearchPanel"
      @toggle-bookmarks="handleToggleBookmarkPanel"
    />

    <!-- Bottom-Left Fixed 2D $UCSICON HUD (Model X/Y Axes & Paper Set-Square) -->
    <UcsIconOverlay
      :visible="ucsIconVisible"
      :is-paper="isActivePaperLayout"
      :rotation-rad="(viewRotationDeg * Math.PI) / 180"
      :theme="resolvedTheme"
    />

    <!-- Bottom-Right Detached 4:3 Interactive Minimap (B-11) -->
    <MinimapOverlay
      :visible="
        activeView === 'workbench' &&
        showMinimap &&
        Boolean(activeDrawing) &&
        !(snapPopoverOpen && isNarrowMobile)
      "
      :thumbnail-url="activeThumbnailUrl"
      :scene-extents="sceneExtents"
      :camera-view-bounds="cameraViewBounds"
      :theme="resolvedTheme"
      :view-rotation-deg="viewRotationDeg"
      @navigate="handleMinimapNavigate"
    />

    <!-- v2.0.0 Bottom Floating Telemetry + OSnap Capsule Row -->
    <AppBottomTelemetryBar
      v-if="activeView === 'workbench' && hasActiveDrawing"
      :coord-text="statusCoordText"
      :coord-x-text="statusCoordParts.x"
      :coord-y-text="statusCoordParts.y"
      :coord-unit="statusCoordParts.unit"
      :space-badge="statusSpaceBadge"
      :active-snap-label="activeSnapLabel"
      :active-snap-kind="activeSnapResult?.kind ?? null"
      :zoom-percent="zoomPercent"
      :layout-name="activeLayout?.name ?? null"
      :primitive-count="totalPrimitiveCount"
      :tile-mounted="tileProgress?.mountedTiles ?? 0"
      :tile-total="tileProgress?.totalTiles ?? 0"
      :is-loading="isLoadingDrawing"
      :snap-enabled="snapEnabled"
      :snap-mask="snapMask"
      :snap-aperture-px="snapAperturePx"
      :has-snap-base-point="Boolean(snapBasePoint)"
      :snap-base-point-text="snapBasePointText"
      :has-active-drawing="Boolean(activeDrawing)"
      :minimap-visible="showMinimap && Boolean(activeDrawing)"
      :has-right-panel-open="Boolean(activeWorkbenchPanel)"
      :snap-settings-open="snapPopoverOpen"
      @toggle-snap="setSnapEnabled"
      @update:snap-settings-open="handleSnapSettingsOpenUpdate"
      @snap-escape-close="handleSnapEscapeClose"
      @update:snap-mask="setSnapMask"
      @update:snap-aperture-px="setSnapAperturePx"
      @clear-snap-base-point="clearSnapBasePoint"
    />

    <!-- Floating Text Search Inspector (B-12 / v2.0.0) -->
    <TextSearchPanel
      :open="activeView === 'workbench' && searchPanelOpen"
      :query="searchQuery"
      :case-sensitive="searchCaseSensitive"
      :loading-index="searchLoadingIndex"
      :searching="searchRunning"
      :index-error="searchIndexError"
      :results="searchResults"
      :active-result-index="activeSearchIndex"
      :has-active-drawing="Boolean(activeDrawing)"
      :active-layout-name="activeLayoutName"
      :is-paper-layout="isActivePaperLayout"
      :layer-names-by-id="layerNamesById"
      :suppress-open-focus="restoringDisplacedSearchFocusSuppress"
      @close="closeSearchPanel"
      @update:query="handleSearchQueryUpdate"
      @update:case-sensitive="handleSearchCaseUpdate"
      @select-result="handleSelectSearchResult"
      @prev-result="handleStepSearchResult(-1)"
      @next-result="handleStepSearchResult(1)"
    />

    <!-- Floating Layout Switcher Inspector -->
    <LayoutPanel
      :open="activeView === 'workbench' && hasActiveDrawing && layoutPanelOpen"
      :layouts="activeDrawing?.layouts ?? []"
      :active-layout-id="activeLayoutId"
      @close="layoutPanelOpen = false"
      @select-layout="loadLayout"
    />

    <!-- Floating Layer Manager Inspector -->
    <LayerPanel
      :key="embedSessionKey"
      :open="activeView === 'workbench' && layerPanelOpen"
      :layers="layers"
      :theme="resolvedTheme"
      @close="layerPanelOpen = false"
      @toggle-layer="handleToggleLayer"
      @show-all="handleShowAllLayers"
      @hide-all="handleHideAllLayers"
    />

    <!-- Floating Drawing Compare & Multi-Overlay Inspector (M3d) -->
    <CompareOverlayPanel
      :open="activeView === 'workbench' && comparePanelOpen"
      :active-tab="compareActiveTab"
      :available-sheets="availableCompareSheets"
      :base-scene-key="diffBaseSceneKey"
      :target-scene-key="diffTargetSceneKey"
      :diff-alignment="diffAlignment"
      :requires-manual-registration="diffRequiresManualRegistration"
      :registration-error="registrationError"
      :visibility="diffVisibility"
      :curtain-enabled="diffCurtainEnabled"
      :hotspot-count="diffHotspots.length"
      :active-hotspot-index="activeHotspotIndex"
      :tiles-syncing="compareTilesSyncing"
      :overlay-sheets="overlaySheets"
      :vram-warning="compareVramWarning"
      @close="
        pendingCompareFileOpen = false;
        compareUploadIntentSeq += 1;
        comparePanelOpen = false;
      "
      @update:active-tab="handleSwitchCompareTab"
      @update:base-scene-key="handleSelectDiffBase"
      @update:target-scene-key="handleSelectDiffTarget"
      @open-compare-file="handleOpenCompareFile"
      @start-registration="handleStartRegistration"
      @reset-alignment="handleResetDiffAlignment"
      @update:visibility="handleUpdateDiffVisibility"
      @update:curtain-enabled="handleUpdateDiffCurtainEnabled"
      @prev-hotspot="handleStepDiffHotspot(-1)"
      @next-hotspot="handleStepDiffHotspot(1)"
      @refresh-hotspots="handleRefreshDiffHotspots"
      @add-overlay-sheet="handleAddOverlaySheet"
      @remove-overlay-sheet="handleRemoveOverlaySheet"
      @set-overlay-visible="handleSetOverlayVisible"
      @set-overlay-opacity="handleSetOverlayOpacity"
      @toggle-overlay-tint="handleToggleOverlayTint"
      @exit-compare="handleExitCompareOverlay"
    />

    <!-- Non-Blocking Floating Display Settings Inspector (B-07 / B-10 / B-17 / v2.0.0) -->
    <DisplaySettingsPanel
      :open="settingsOpen"
      :mode="displaySettingsMode"
      :theme-preference="themePreference"
      :resolved-theme="resolvedTheme"
      :show-lineweight="showLineweight"
      :show-text="showText"
      :show-minimap="showMinimap"
      :show-ucs-icon="showUcsIcon"
      :view-rotation-deg="viewRotationDeg"
      :watermark-enabled="watermarkEnabled"
      :watermark-enforced="watermarkEnforced"
      @close="settingsOpen = false"
      @update:theme-preference="setThemePreference"
      @update:show-lineweight="setShowLineweight"
      @update:show-text="setShowText"
      @update:show-minimap="setShowMinimap"
      @update:show-ucs-icon="setShowUcsIcon"
      @update:view-rotation-deg="setViewRotationDeg"
      @update:watermark-enabled="handleSetWatermarkEnabled"
    />

    <!-- Native Modal Engineering Print & Export Dialog (M4d: O-02 / O-04 / B-17) -->
    <PrintExportDialog
      :open="printDialogOpen"
      :doc-id="activeDocId ?? ''"
      :rev-id="activeRevId ?? ''"
      :doc-title="activeDrawing?.title ?? ''"
      :layout-name="activeLayoutName"
      :watermark-enabled="watermarkEnabled"
      :watermark-enforced="watermarkEnforced"
      :window-crop-bbox="printWindowCropBbox"
      :capture-preview="handleCapturePrintPreview"
      @close="printDialogOpen = false"
      @request-window-crop="handleRequestPrintWindowCrop"
    />

    <!-- Left Compact Measurement Tool Sub-Panel (PR 1 Stitch UX) -->
    <MeasureToolSubPanel
      :open="
        activeView === 'workbench' &&
        measureActive &&
        measureSubPanelOpen &&
        activeLeftOverlay === null &&
        !(isNarrowMobile && (activeWorkbenchPanel !== null || identityPopoverOpen)) &&
        !registrationWizard?.active
      "
      :active-mode="measureMode"
      :scale-drawer-open="measureScaleDrawerOpen"
      :calibration-factor="activeCalibrationFactor"
      :active-space-badge="formatMeasureSpaceBadge(activeMeasureSpace)"
      :ledger-open="measureLedgerOpen"
      :item-count="activeMeasureItems.length"
      :two-point-cal-active="twoPointCalActive"
      :hint-text="measureHintText"
      @collapse="exitMeasureMode"
      @update:active-mode="handleSetMeasureMode"
      @update:scale-drawer-open="handleSetMeasureScaleDrawerOpen"
      @update:calibration-factor="handleApplyCalibrationFactor"
      @update:ledger-open="handleSetMeasureLedgerOpen"
      @start-two-point-pick="handleStartTwoPointCalibrationPick('subpanel')"
    />

    <!-- Independent Right-Hand Measurement Ledger Drawer (PR 1 Stitch UX) -->
    <MeasureLedgerPanel
      :open="activeView === 'workbench' && measureLedgerOpen && !registrationWizard?.active"
      :items="activeMeasureItems"
      :selected-id="selectedMeasureId"
      :display-unit="measureDisplayUnit"
      :precision="measurePrecision"
      :calibration-factor="activeCalibrationFactor"
      :calibration-preset-label="activeCalibrationState.presetLabel"
      @close="handleCloseMeasureLedger"
      @update:display-unit="handleSetMeasureDisplayUnit"
      @update:precision="handleSetMeasurePrecision"
      @open-calibration="handleOpenMeasureCalibration"
      @focus="handleFocusMeasurement"
      @copy="handleCopyMeasurement"
      @remove="handleRemoveMeasurement"
      @clear="handleClearMeasurements"
    />

    <!-- Native Modal Scale Calibration & Precision Dialog (M3c: M-07 / M-08) -->
    <MeasureCalibrationDialog
      :open="measureCalibrationOpen"
      :active-space="activeMeasureSpace"
      :available-spaces="availableMeasureSpaces"
      :calibration-factor="activeCalibrationFactor"
      :calibration-preset-label="activeCalibrationState.presetLabel"
      :precision="measurePrecision"
      :source-unit-override="measureSourceUnitOverride"
      :detected-ins-units="activeMeasureUnitMeta.insUnits"
      :two-point-raw-length="activeTwoPointRawLength"
      @close="measureCalibrationOpen = false"
      @select-space="handleSelectCalibrationSpace"
      @apply-preset="handleApplyCalibrationPreset"
      @apply-factor="handleApplyCalibrationFactor"
      @reset-calibration="handleResetCalibration"
      @start-two-point-pick="handleStartTwoPointCalibrationPick('dialog')"
      @apply-two-point-calibration="handleApplyTwoPointCalibration"
      @update:precision="handleSetMeasurePrecision"
      @update:source-unit-override="handleSetMeasureSourceUnitOverride"
    />

    <!-- Left Compact 3x4 Markup Tool Sub-Panel (PR 2 Stitch UX) -->
    <MarkupToolSubPanel
      :open="
        activeView === 'workbench' &&
        markupActive &&
        markupSubPanelOpen &&
        activeLeftOverlay === null &&
        !(isNarrowMobile && (activeWorkbenchPanel !== null || identityPopoverOpen)) &&
        !registrationWizard?.active
      "
      :active-kind="markupKind"
      :active-color="isReviewStage2 ? markupReviewTextColor : markupColor"
      :active-line-width="markupLineWidth"
      :markups-visible="markupsVisible"
      :ledger-open="markupListOpen"
      :item-count="activeMarkupItems.length"
      :can-undo="markupCanUndo"
      :can-redo="markupCanRedo"
      :can-create-annotation="canCreateAnnotation"
      :stamp-picker-open="stampPickerOpen"
      :stamp-preset="stampPreset"
      :stamp-custom-title="stampCustomTitle"
      :stamp-custom-author="stampCustomAuthor"
      :stamp-custom-date="stampCustomDate"
      :review-shape="markupReviewShape"
      :review-border-style="markupReviewBorderStyle"
      :review-stage="markupReviewStage"
      :leader-stage="markupLeaderStage"
      :cloud-has-draft="markupKind === 'rev-cloud-poly' && markupDraftPointsWcs.length > 0"
      :text-editing="inlineMarkupEditor?.kind === 'text'"
      :transient-hint="markupTransientHint"
      @collapse="exitMarkupMode"
      @update:active-kind="handleSetMarkupKind"
      @update:active-color="handleSetMarkupColor"
      @update:active-line-width="markupLineWidth = $event"
      @update:ledger-open="handleSetMarkupLedgerOpen"
      @update:review-shape="handleSetMarkupReviewShape"
      @update:review-border-style="handleSetMarkupReviewBorderStyle"
      @toggle-visible="handleToggleMarkupsVisible"
      @undo="handleMarkupUndo"
      @redo="handleMarkupRedo"
      @update:stamp-picker-open="stampPickerOpen = $event"
      @update:stamp-preset="stampPreset = $event"
      @update:stamp-custom-title="stampCustomTitle = $event"
      @update:stamp-custom-author="stampCustomAuthor = $event"
      @update:stamp-custom-date="stampCustomDate = $event"
    />

    <!-- Viewport-Clamped Selection Action Capsule above selected annotation -->
    <MarkupSelectionCapsule
      :open="markupSelectionCapsule.open"
      :item="markupSelectionCapsule.item"
      :left-px="markupSelectionCapsule.leftPx"
      :top-px="markupSelectionCapsule.topPx"
      :can-delete="markupSelectionCapsule.canDelete"
      @detail="handleSelectionCapsuleDetail"
      @delete="handleDeleteMarkupById"
    />

    <!-- Viewport-Clamped Selection Action Capsule above/below clicked measurement callout card -->
    <MeasureSelectionCapsule
      :open="measureSelectionCapsule.open"
      :item="measureSelectionCapsule.item"
      :left-px="measureSelectionCapsule.leftPx"
      :top-px="measureSelectionCapsule.topPx"
      @delete="handleRemoveMeasurement"
    />

    <!-- Independent Right-Hand Markup Ledger Drawer (PR 2 Stitch UX) -->
    <MarkupListPanel
      :open="activeView === 'workbench' && markupListOpen && !registrationWizard?.active"
      :quick-status-group="markupQuickFilter"
      :filters="markupListFilters"
      :reply-drafts="markupReplyDrafts"
      :items="activeMarkupItems"
      :selected-id="selectedMarkupId"
      :can-reply-annotation="canReplyAnnotation"
      :can-manage-annotation="canManageAnnotation"
      :reviewer-sub="reviewerSub"
      :submitting-reply-ids="submittingReplyIds"
      :client="client"
      :snapshot-cache="snapshotBlobCache"
      :active-doc-id="activeDocId"
      :active-rev-no="activeDrawing?.revNo ?? null"
      @close="handleCloseMarkupLedger"
      @update:quick-status-group="markupQuickFilter = $event"
      @update:filters="markupListFilters = $event"
      @update:reply-draft="handleUpdateMarkupReplyDraft"
      @focus="handleFocusAnnotation"
      @select="
        selectedMeasureId = null;
        measureSelectionCapsuleActive = false;
        selectedMarkupId = $event;
        markupManager.select($event);
        markupVersion += 1;
      "
      @delete-item="handleDeleteMarkupById"
      @request-clear-all="clearMarkupsDialogOpen = true"
      @add-reply="handleAddAnnotationReply"
      @transition-status="handleTransitionAnnotationStatus"
      @reanchor-single="handleReanchorSingle"
      @reanchor-batch-moved="handleReanchorBatchMoved"
      @open-photo-lightbox="handleOpenPhotoLightbox"
    />

    <!-- Non-blocking Site Photo-Pin Upload Composer (17th MarkupKind) -->
    <div
      v-if="photoPinComposer"
      role="region"
      aria-label="现场照片图钉上传"
      class="fixed left-1/2 top-1/2 -translate-x-1/2 -translate-y-1/2 z-[45] w-[min(360px,calc(100vw-32px))] rounded-lg border border-border bg-surface-elevated backdrop-blur-lg p-3 shadow-window flex flex-col gap-2.5"
      data-testid="photo-pin-composer"
    >
      <div class="flex items-center justify-between gap-2 border-b border-border pb-2">
        <h2 class="m-0 text-section font-medium text-foreground">现场照片图钉</h2>
        <IconButton
          label="关闭现场照片图钉"
          data-testid="btn-photo-pin-cancel"
          @click="closePhotoPinComposer"
        >
          <RiCloseLine class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
        </IconButton>
      </div>
      <label
        class="flex items-center justify-center gap-1.5 min-h-9 px-3 py-2 rounded-sm border border-dashed border-border bg-surface-dim text-control text-text-secondary hover:border-outline hover:text-foreground cursor-pointer transition-colors duration-150 ease-out"
      >
        <RiImageAddLine class="w-[15px] h-[15px] text-focus-accent shrink-0" aria-hidden="true" />
        <span>选择现场照片（支持多选）</span>
        <input
          type="file"
          accept="image/*"
          multiple
          class="visually-hidden"
          data-testid="photo-pin-file-input"
          @change="handlePhotoPinFilesChange"
        />
      </label>
      <div
        v-if="photoPinComposer.files.length > 0"
        class="grid grid-cols-4 gap-1.5"
        data-testid="photo-pin-preview-list"
      >
        <div
          v-for="(entry, idx) in photoPinComposer.files"
          :key="entry.previewUrl || idx"
          class="aspect-square rounded-sm border border-border overflow-hidden bg-background"
        >
          <img
            v-if="entry.previewUrl"
            :src="entry.previewUrl"
            :alt="entry.name"
            class="w-full h-full object-cover block"
          />
        </div>
      </div>
      <Input
        v-model="photoPinComposer.caption"
        type="text"
        placeholder="输入现场照片说明（可选）"
        aria-label="现场照片说明"
        data-testid="photo-pin-caption-input"
      />
      <div class="flex items-center justify-end gap-2">
        <Button
          variant="outline"
          size="sm"
          @click="closePhotoPinComposer"
        >
          取消
        </Button>
        <Button
          variant="primary"
          size="sm"
          :disabled="photoPinComposer.uploading"
          data-testid="btn-photo-pin-confirm"
          @click="handleConfirmPhotoPinComposer"
        >
          {{ photoPinComposer.uploading ? '上传中...' : `保存图钉 (${photoPinComposer.files.length}张)` }}
        </Button>
      </div>
    </div>

    <!-- High-Res Photo-Pin Lightbox Modal (Native <dialog> focus trap, unmounted when closed) -->
    <Dialog
      v-if="photoPinLightbox"
      :open="true"
      :title="`${photoPinLightbox.urls[photoPinLightbox.index]?.caption || '现场照片'} (${photoPinLightbox.index + 1}/${photoPinLightbox.urls.length})`"
      title-id="photo-pin-lightbox-title"
      close-label="关闭照片灯箱"
      close-test-id="btn-close-photo-lightbox"
      class="w-[min(900px,92vw)] max-h-[88vh]"
      data-testid="photo-pin-lightbox"
      @close="photoPinLightbox = null"
    >
      <div class="flex flex-col gap-2.5 p-3">
        <div class="flex items-center justify-center min-h-[200px] max-h-[70vh] overflow-hidden bg-background rounded-sm">
          <img
            v-if="photoPinLightbox.urls[photoPinLightbox.index]?.src"
            :src="photoPinLightbox.urls[photoPinLightbox.index]!.src!"
            :alt="photoPinLightbox.urls[photoPinLightbox.index]?.caption || '现场照片'"
            class="max-w-full max-h-[68vh] object-contain block"
            data-testid="photo-pin-lightbox-img"
          />
          <span v-else class="text-meta text-text-secondary">照片加载中...</span>
        </div>
        <div v-if="photoPinLightbox.urls.length > 1" class="flex items-center justify-between gap-2">
          <Button
            variant="outline"
            size="sm"
            data-testid="btn-photo-lightbox-prev"
            @click="photoPinLightbox = { ...photoPinLightbox, index: (photoPinLightbox.index - 1 + photoPinLightbox.urls.length) % photoPinLightbox.urls.length }"
          >
            上一张
          </Button>
          <Button
            variant="outline"
            size="sm"
            data-testid="btn-photo-lightbox-next"
            @click="photoPinLightbox = { ...photoPinLightbox, index: (photoPinLightbox.index + 1) % photoPinLightbox.urls.length }"
          >
            下一张
          </Button>
        </div>
      </div>
    </Dialog>

    <!-- Floating Viewport Bookmarks Inspector (M4b: A-13) -->
    <BookmarkPanel
      :open="activeView === 'workbench' && bookmarkPanelOpen"
      :bookmarks="activeBookmarks"
      :active-layout-name="activeLayoutName"
      :can-manage-bookmarks="canManageBookmarks"
      @close="closeBookmarkPanel"
      @create="handleCreateBookmark"
      @rename="handleRenameBookmark"
      @remove="handleRemoveBookmark"
      @jump="handleJumpToBookmark"
    />

    <!-- Native Modal Confirm Clear All Markups Dialog (M4b: A-09) -->
    <ClearMarkupsConfirmDialog
      :open="clearMarkupsDialogOpen"
      :layout-name="activeLayoutName"
      :markup-count="activeMarkupItems.length"
      :can-manage-annotation="canManageAnnotation"
      @cancel="clearMarkupsDialogOpen = false"
      @confirm="handleConfirmClearAllMarkups"
    />

    <!-- Canvas Right-Click Context Menu -->
    <CanvasContextMenu
      :open="activeView === 'workbench' && contextMenu.open"
      :x="contextMenu.x"
      :y="contextMenu.y"
      @close="closeContextMenu"
      @fit="handleFitExtents"
      @zoom-window="handleToggleZoomWindow"
      @toggle-background="toggleBackgroundTheme"
      @toggle-layers="layerPanelOpen = !layerPanelOpen"
    />
  </div>
</template>
