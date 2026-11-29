<script setup lang="ts">
import {
  RiAspectRatioLine,
  RiCloseLine,
  RiEqualizer2Line,
  RiErrorWarningLine,
  RiFolderOpenLine,
  RiFullscreenExitLine,
  RiFullscreenLine,
  RiImageAddLine,
  RiLayoutGridLine,
  RiSearchLine,
  RiStackLine,
  RiZoomInLine,
} from '@remixicon/vue';
import {
  SDK_VERSION,
  SharedXcfWorkerBridge,
  XCadClient,
  XCadViewer,
  makeSceneKey,
  type BackgroundTheme,
  type DrawingDetailDto,
  type HealthStatus,
  type LayoutDto,
  type ScreenRect,
  type TextSearchMatch,
  type ThumbnailBitmapResult,
  type TileStreamProgress,
  type ViewerLayerState,
  type ViewerSceneSummary,
  type ViewerTool,
  type WorldCoords,
} from '@xcad/sdk';
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue';
import CanvasContextMenu from './components/CanvasContextMenu.vue';
import DisplaySettingsDialog, { type ThemePreference } from './components/DisplaySettingsDialog.vue';
import DrawingTabStrip from './components/DrawingTabStrip.vue';
import GridOverviewPanel, { type GridOverviewItem } from './components/GridOverviewPanel.vue';
import LayerPanel from './components/LayerPanel.vue';
import MinimapOverlay from './components/MinimapOverlay.vue';
import TextSearchPanel from './components/TextSearchPanel.vue';
import {
  chunkCompanionImageUploads,
  partitionUploadFilesWithSniff,
} from './file-grouping';
import { computeMatchFocusRteBbox, drawSearchHighlights } from './search-highlight';

const THEME_STORAGE_KEY = 'xcad-color-scheme';
const THUMB_WIDTH = 256;
const THUMB_HEIGHT = 192;

const props = defineProps<{
  client?: XCadClient;
  apiBaseUrl?: string;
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
const searchOverlayCanvasRef = ref<HTMLCanvasElement | null>(null);
const fileInputRef = ref<HTMLInputElement | null>(null);
const companionFileInputRef = ref<HTMLInputElement | null>(null);
let viewer: XCadViewer | null = null;
let fallbackSearchBridge: SharedXcfWorkerBridge | null = null;
let loadRequestSeq = 0;
let searchRequestSeq = 0;
let thumbCanvas: HTMLCanvasElement | null = null;
let dragEnterDepth = 0;

// Diagnostics & runtime status
const wasmHandshake = ref<string>('检测中');
const wasmError = ref<string | null>(null);
const serverHealth = ref<HealthStatus | null>(null);
const serverError = ref<string | null>(null);
const webglError = ref<string | null>(null);
const errorMessage = ref<string | null>(null);
const isLoadingDrawing = ref<boolean>(false);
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
const loadedSceneKeys = new Set<string>();
const searchIndexLoadedKeys = new Set<string>();
const inFlightSearchLoads = new Map<string, Promise<boolean>>();
const completedThumbnailScenes = new Set<string>();
const closedDocIds = new Set<string>();
const thumbnailsBySceneKey = ref<Record<string, string>>({});

// UI overlays & display parameters
const layerPanelOpen = ref<boolean>(false);
const settingsOpen = ref<boolean>(false);
const gridOverviewOpen = ref<boolean>(false);
const searchPanelOpen = ref<boolean>(false);
const activeTool = ref<ViewerTool>('pan');
const isFullscreen = ref<boolean>(false);
const showLineweight = ref<boolean>(true);
const lineweightScale = ref<number>(1.0);
const showText = ref<boolean>(true);
const showMinimap = ref<boolean>(true);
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

// Telemetry & camera sync for Minimap + Search Highlights
const pointerWorld = ref<WorldCoords | null>(null);
const zoomPercent = ref<number>(100);
const sceneExtents = ref<[number, number, number, number] | null>(null);
const cameraViewBounds = ref<[number, number, number, number] | null>(null);

// Color scheme state (persists explicit 'dark' | 'light' | 'gray' | 'system' in localStorage)
const systemPrefersDark = ref<boolean>(readSystemPrefersDark());
const themePreference = ref<ThemePreference>(readSavedThemePreference());
const resolvedTheme = computed<BackgroundTheme>(() =>
  themePreference.value === 'system'
    ? systemPrefersDark.value
      ? 'dark'
      : 'light'
    : themePreference.value,
);

const activeDrawing = computed<DrawingDetailDto | null>(
  () => drawings.value.find((d) => d.docId === activeDocId.value) ?? null,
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
const totalPrimitiveCount = computed(() => {
  const counts = sceneSummary.value?.counts;
  if (!counts) return activeLayout.value?.primCount ?? 0;
  const baseCount = counts.lines + counts.tris + counts.texts;
  const tilePrims =
    sceneSummary.value?.tiles?.reduce((acc, t) => acc + Math.max(0, t.primCount), 0) ?? 0;
  return Math.max(activeLayout.value?.primCount ?? 0, baseCount + tilePrims);
});

const gridOverviewItems = computed<GridOverviewItem[]>(() => {
  const items: GridOverviewItem[] = [];
  for (const doc of drawings.value) {
    for (const lay of doc.layouts) {
      const sceneKey = makeSceneKey(doc.docId, lay.layoutId);
      items.push({
        sceneKey,
        docId: doc.docId,
        layoutId: lay.layoutId,
        title: doc.title,
        layoutName: lay.name,
        primCount: lay.primCount,
        isActive: doc.docId === activeDocId.value && lay.layoutId === activeLayoutId.value,
        thumbnailUrl: thumbnailsBySceneKey.value[sceneKey] ?? null,
      });
    }
  }
  return items;
});

function readSystemPrefersDark(): boolean {
  if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') {
    return true;
  }
  return window.matchMedia('(prefers-color-scheme: dark)').matches;
}

function readSavedThemePreference(): ThemePreference {
  try {
    const saved = localStorage.getItem(THEME_STORAGE_KEY);
    if (saved === 'dark' || saved === 'light' || saved === 'gray' || saved === 'system') {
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
    if (themePreference.value === 'system') {
      meta?.setAttribute('content', 'light dark');
      document.documentElement.removeAttribute('data-theme');
    } else if (themePreference.value === 'gray') {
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
    if (activeSceneKey.value) {
      void refreshSceneThumbnail(activeSceneKey.value);
    }
  }
  redrawSearchOverlay();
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

function handleLineweightScaleInput(factor: number): void {
  lineweightScale.value = factor;
  if (viewer && !viewer.isDisposed()) {
    viewer.setLineweightScale(factor);
  }
}

function handleLineweightScaleCommit(): void {
  if (viewer && !viewer.isDisposed()) {
    viewer.commitLineweightScale();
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
  settingsOpen.value = true;
  void refreshDiagnostics();
}

function triggerFileDialog(): void {
  fileInputRef.value?.click();
}

function triggerCompanionUpload(docId: string): void {
  companionTargetDocId.value = docId;
  companionFileInputRef.value?.click();
}

async function handleFileInputChange(ev: Event): Promise<void> {
  const input = ev.target as HTMLInputElement;
  const files = input.files ? Array.from(input.files) : [];
  input.value = '';
  if (files.length === 0) return;
  await uploadFileBatch(files);
}

async function handleCompanionFileChange(ev: Event): Promise<void> {
  const input = ev.target as HTMLInputElement;
  const files = input.files ? Array.from(input.files) : [];
  input.value = '';
  const targetDocId = companionTargetDocId.value ?? activeDocId.value;
  companionTargetDocId.value = null;
  if (!targetDocId || files.length === 0) return;
  await uploadMissingImagesForDoc(targetDocId, files);
}

function handleDragEnter(): void {
  dragEnterDepth += 1;
  isDragOver.value = true;
}

function handleDragLeave(): void {
  dragEnterDepth = Math.max(0, dragEnterDepth - 1);
  if (dragEnterDepth === 0) {
    isDragOver.value = false;
  }
}

async function handleFileDrop(ev: DragEvent): Promise<void> {
  dragEnterDepth = 0;
  isDragOver.value = false;
  const files = ev.dataTransfer?.files ? Array.from(ev.dataTransfer.files) : [];
  if (files.length === 0) return;
  await uploadFileBatch(files);
}

function resetSearchForSceneChange(): void {
  searchRequestSeq += 1;
  searchResults.value = [];
  activeSearchIndex.value = -1;
  searchIndexError.value = null;
  redrawSearchOverlay();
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
): Promise<boolean> {
  const sceneKey = makeSceneKey(doc.docId, layout.layoutId);
  const isDocStillOpen = () =>
    !closedDocIds.has(doc.docId) && drawings.value.some((d) => d.docId === doc.docId);

  if (!isDocStillOpen()) return false;

  if (!forceReload && viewer && !viewer.isDisposed() && loadedSceneKeys.has(sceneKey)) {
    const cached = viewer.switchScene(sceneKey);
    if (cached && reqId === loadRequestSeq && isDocStillOpen()) {
      activeDocId.value = doc.docId;
      activeLayoutId.value = layout.layoutId;
      docLastLayoutMap.set(doc.docId, layout.layoutId);
      sceneSummary.value = cached;
      layers.value = cached.layers.map((l) => ({ ...l }));
      sceneExtents.value = normalizeExtentsFromSummary(cached);
      tileProgress.value = viewer.getTileProgress(sceneKey);
      syncLayoutPrimCount(doc.docId, layout.layoutId, cached);
      resetSearchForSceneChange();
      syncCameraSnapshot();
      if (doc.rasterBindings && Object.keys(doc.rasterBindings).length > 0) {
        void viewer.updateRasterBindings(doc.rasterBindings, sceneKey, client);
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

  const xcfBuffer = await client.fetchLayoutXcf(layout.xcfUrl);
  if (reqId !== loadRequestSeq || !isDocStillOpen()) return false;

  if (viewer && !viewer.isDisposed()) {
    const summary = await viewer.loadSceneBuffer(sceneKey, xcfBuffer, {
      docId: doc.docId,
      layoutId: layout.layoutId,
      ...(doc.rasterBindings ? { rasterBindings: doc.rasterBindings } : {}),
      client,
    });
    if (!isDocStillOpen()) {
      viewer.closeScene(sceneKey);
      return false;
    }
    if (reqId !== loadRequestSeq) return false;
    loadedSceneKeys.add(sceneKey);
    completedThumbnailScenes.delete(sceneKey);
    searchIndexLoadedKeys.delete(sceneKey);
    activeDocId.value = doc.docId;
    activeLayoutId.value = layout.layoutId;
    docLastLayoutMap.set(doc.docId, layout.layoutId);
    sceneSummary.value = summary;
    layers.value = summary.layers.map((l) => ({ ...l }));
    sceneExtents.value = normalizeExtentsFromSummary(summary);
    tileProgress.value = viewer.getTileProgress(sceneKey);
    syncLayoutPrimCount(doc.docId, layout.layoutId, summary);
    resetSearchForSceneChange();
    syncCameraSnapshot();
    void refreshSceneThumbnail(sceneKey);
    if (searchPanelOpen.value) {
      void ensureSearchIndexAndRun();
    }
    return true;
  }

  // Headless / no-WebGL2 fallback: still commit selection atomically after fetch succeeds.
  if (reqId !== loadRequestSeq || !isDocStillOpen()) return false;
  activeDocId.value = doc.docId;
  activeLayoutId.value = layout.layoutId;
  docLastLayoutMap.set(doc.docId, layout.layoutId);
  resetSearchForSceneChange();
  if (searchPanelOpen.value) {
    void ensureSearchIndexAndRun();
  }
  return true;
}

function upsertDrawing(detail: DrawingDetailDto): void {
  if (closedDocIds.has(detail.docId)) return;
  const existingIdx = drawings.value.findIndex((d) => d.docId === detail.docId);
  if (existingIdx >= 0) {
    drawings.value.splice(existingIdx, 1, detail);
  } else {
    drawings.value.unshift(detail);
  }
}

async function uploadFileBatch(files: File[]): Promise<void> {
  const { cadFiles, rasterFiles } = await partitionUploadFilesWithSniff(files);

  // Dropping only raster images while a drawing is active triggers Stage-2 companion binding!
  if (cadFiles.length === 0 && rasterFiles.length > 0 && activeDocId.value) {
    await uploadMissingImagesForDoc(activeDocId.value, rasterFiles);
    return;
  }
  if (cadFiles.length === 0) return;

  const imageChunks = chunkCompanionImageUploads(rasterFiles);
  const firstImageChunk = imageChunks[0];
  const extraImageChunks = imageChunks.slice(1);
  const reqId = ++loadRequestSeq;
  errorMessage.value = null;
  isLoadingDrawing.value = true;
  gridOverviewOpen.value = false;

  const errors: string[] = [];
  let lastDetail: DrawingDetailDto | null = null;

  try {
    for (const cadFile of cadFiles) {
      try {
        let detail = await client.uploadDrawingWithAssets(
          cadFile,
          cadFile.name,
          firstImageChunk && firstImageChunk.length > 0 ? firstImageChunk : undefined,
        );
        closedDocIds.delete(detail.docId);
        // Upload any companion rasters beyond the 64-file multipart cap in follow-up chunks.
        for (const chunk of extraImageChunks) {
          if (closedDocIds.has(detail.docId)) break;
          detail = await client.uploadCompanionImages(detail.docId, chunk);
        }
        if (!closedDocIds.has(detail.docId)) {
          upsertDrawing(detail);
          lastDetail = detail;
        }
      } catch (err) {
        errors.push(err instanceof Error ? err.message : String(err));
      }
    }

    if (lastDetail && reqId === loadRequestSeq && !closedDocIds.has(lastDetail.docId)) {
      const initialLayout =
        lastDetail.layouts.find((l) => !l.isPaper) ?? lastDetail.layouts[0] ?? null;
      if (initialLayout) {
        try {
          await activateDrawingLayout(lastDetail, initialLayout, reqId, true);
        } catch (err) {
          errors.push(err instanceof Error ? err.message : String(err));
        }
      } else if (reqId === loadRequestSeq) {
        activeDocId.value = lastDetail.docId;
        activeLayoutId.value = null;
      }
    }

    if (errors.length > 0 && reqId === loadRequestSeq) {
      errorMessage.value = errors.join('；');
    }
  } finally {
    if (reqId === loadRequestSeq) {
      isLoadingDrawing.value = false;
    }
  }
}

async function uploadMissingImagesForDoc(docId: string, files: File[]): Promise<void> {
  const chunks = chunkCompanionImageUploads(files);
  if (chunks.length === 0) return;
  errorMessage.value = null;
  try {
    let updated: DrawingDetailDto | null = null;
    for (const chunk of chunks) {
      if (closedDocIds.has(docId) || !drawings.value.some((d) => d.docId === docId)) {
        return;
      }
      updated = await client.uploadCompanionImages(docId, chunk);
    }
    if (!updated || closedDocIds.has(docId) || !drawings.value.some((d) => d.docId === docId)) {
      return;
    }
    upsertDrawing(updated);

    if (viewer && !viewer.isDisposed() && updated.rasterBindings) {
      for (const lay of updated.layouts) {
        const key = makeSceneKey(updated.docId, lay.layoutId);
        if (loadedSceneKeys.has(key)) {
          await viewer.updateRasterBindings(updated.rasterBindings, key, client);
        }
      }
      if (activeSceneKey.value) {
        void refreshSceneThumbnail(activeSceneKey.value);
      }
    }
  } catch (err) {
    errorMessage.value = err instanceof Error ? err.message : String(err);
  }
}

async function selectDrawing(doc: DrawingDetailDto): Promise<void> {
  if (doc.docId === activeDocId.value && !gridOverviewOpen.value) return;
  const preferredLayoutId = docLastLayoutMap.get(doc.docId);
  const targetLayout =
    doc.layouts.find((l) => l.layoutId === preferredLayoutId) ??
    doc.layouts.find((l) => !l.isPaper) ??
    doc.layouts[0] ??
    null;
  if (!targetLayout) return;

  const reqId = ++loadRequestSeq;
  errorMessage.value = null;
  isLoadingDrawing.value = true;
  gridOverviewOpen.value = false;
  try {
    await activateDrawingLayout(doc, targetLayout, reqId);
  } catch (err) {
    if (reqId === loadRequestSeq) {
      errorMessage.value = err instanceof Error ? err.message : String(err);
    }
  } finally {
    if (reqId === loadRequestSeq) {
      isLoadingDrawing.value = false;
    }
  }
}

async function closeDrawing(docId: string): Promise<void> {
  const idx = drawings.value.findIndex((d) => d.docId === docId);
  if (idx < 0) return;
  closedDocIds.add(docId);
  const closingDoc = drawings.value[idx]!;
  drawings.value.splice(idx, 1);
  docLastLayoutMap.delete(docId);

  const nextThumbs = { ...thumbnailsBySceneKey.value };
  for (const lay of closingDoc.layouts) {
    const key = makeSceneKey(docId, lay.layoutId);
    if (loadedSceneKeys.has(key)) {
      viewer?.closeScene(key);
      loadedSceneKeys.delete(key);
    }
    fallbackSearchBridge?.evictScene(key);
    searchIndexLoadedKeys.delete(key);
    inFlightSearchLoads.delete(key);
    completedThumbnailScenes.delete(key);
    delete nextThumbs[key];
  }
  thumbnailsBySceneKey.value = nextThumbs;

  if (activeDocId.value !== docId) return;

  const nextDoc = drawings.value[idx] ?? drawings.value[idx - 1] ?? null;
  if (!nextDoc) {
    loadRequestSeq += 1;
    activeDocId.value = null;
    activeLayoutId.value = null;
    sceneSummary.value = null;
    layers.value = [];
    sceneExtents.value = null;
    cameraViewBounds.value = null;
    tileProgress.value = null;
    resetSearchForSceneChange();
    return;
  }

  await selectDrawing(nextDoc);
}

async function loadLayout(layout: LayoutDto): Promise<void> {
  const doc = activeDrawing.value;
  if (!doc || layout.layoutId === activeLayoutId.value) return;

  const reqId = ++loadRequestSeq;
  errorMessage.value = null;
  isLoadingDrawing.value = true;
  try {
    await activateDrawingLayout(doc, layout, reqId);
  } catch (err) {
    if (reqId === loadRequestSeq) {
      errorMessage.value = err instanceof Error ? err.message : String(err);
    }
  } finally {
    if (reqId === loadRequestSeq) {
      isLoadingDrawing.value = false;
    }
  }
}

async function populateGridOverviewThumbnails(): Promise<void> {
  if (!viewer || viewer.isDisposed()) return;
  for (const doc of drawings.value) {
    for (const lay of doc.layouts) {
      if (!gridOverviewOpen.value || !viewer || viewer.isDisposed()) return;
      if (closedDocIds.has(doc.docId)) continue;
      const key = makeSceneKey(doc.docId, lay.layoutId);
      if (thumbnailsBySceneKey.value[key]) continue;
      try {
        if (!loadedSceneKeys.has(key)) {
          const xcfBuffer = await client.fetchLayoutXcf(lay.xcfUrl);
          if (!gridOverviewOpen.value || !viewer || viewer.isDisposed() || closedDocIds.has(doc.docId)) {
            return;
          }
          const summary = await viewer.loadSceneBuffer(key, xcfBuffer, {
            docId: doc.docId,
            layoutId: lay.layoutId,
            ...(doc.rasterBindings ? { rasterBindings: doc.rasterBindings } : {}),
            client,
            activate: false,
          });
          loadedSceneKeys.add(key);
          syncLayoutPrimCount(doc.docId, lay.layoutId, summary);
        }
        await refreshSceneThumbnail(key);
      } catch {
        // Keep card placeholder if a background layout is still building or unavailable.
      }
    }
  }
}

async function handleToggleGridOverview(): Promise<void> {
  const nextOpen = !gridOverviewOpen.value;
  gridOverviewOpen.value = nextOpen;
  if (nextOpen) {
    if (activeSceneKey.value) {
      await refreshSceneThumbnail(activeSceneKey.value);
    }
    void populateGridOverviewThumbnails();
  }
}

async function handleSelectGridItem(item: GridOverviewItem): Promise<void> {
  const doc = drawings.value.find((d) => d.docId === item.docId);
  const lay = doc?.layouts.find((l) => l.layoutId === item.layoutId);
  gridOverviewOpen.value = false;
  if (!doc || !lay) return;
  if (doc.docId === activeDocId.value && lay.layoutId === activeLayoutId.value) {
    return;
  }

  const reqId = ++loadRequestSeq;
  errorMessage.value = null;
  isLoadingDrawing.value = true;
  try {
    await activateDrawingLayout(doc, lay, reqId);
  } catch (err) {
    if (reqId === loadRequestSeq) {
      errorMessage.value = err instanceof Error ? err.message : String(err);
    }
  } finally {
    if (reqId === loadRequestSeq) {
      isLoadingDrawing.value = false;
    }
  }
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
    searchResults.value = [];
    activeSearchIndex.value = -1;
    redrawSearchOverlay();
    return;
  }

  const ready = await ensureSearchIndexForActiveLayout();
  if (!ready || reqId !== searchRequestSeq || activeSceneKey.value !== key || !searchPanelOpen.value) {
    return;
  }

  searchRunning.value = true;
  try {
    const hits =
      viewer && !viewer.isDisposed()
        ? await viewer.searchText(
            query,
            { caseSensitive: searchCaseSensitive.value, maxResults: 200 },
            key,
          )
        : fallbackSearchBridge
          ? await fallbackSearchBridge.searchText(key, query, {
              caseSensitive: searchCaseSensitive.value,
              maxResults: 200,
            })
          : [];
    if (reqId !== searchRequestSeq || activeSceneKey.value !== key || !searchPanelOpen.value) {
      return;
    }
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
  searchPanelOpen.value = !searchPanelOpen.value;
  if (searchPanelOpen.value) {
    gridOverviewOpen.value = false;
    void ensureSearchIndexAndRun();
  } else {
    redrawSearchOverlay();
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
}

function handleShowAllLayers(): void {
  if (viewer && !viewer.isDisposed()) {
    viewer.setAllLayersVisibility(true);
  }
  layers.value = layers.value.map((l) => ({ ...l, runtimeVisible: true }));
}

function handleHideAllLayers(): void {
  if (viewer && !viewer.isDisposed()) {
    viewer.setAllLayersVisibility(false);
  }
  layers.value = layers.value.map((l) => ({ ...l, runtimeVisible: false }));
}

function handleFitExtents(): void {
  if (viewer && !viewer.isDisposed()) {
    viewer.fitExtents();
    syncCameraSnapshot();
  }
}

function handleToggleZoomWindow(): void {
  const next: ViewerTool = activeTool.value === 'zoom-window' ? 'pan' : 'zoom-window';
  activeTool.value = next;
  if (viewer && !viewer.isDisposed()) {
    viewer.setTool(next);
  }
}

async function handleToggleFullscreen(): Promise<void> {
  if (typeof document === 'undefined') return;
  try {
    if (!document.fullscreenElement) {
      await document.documentElement.requestFullscreen?.();
    } else {
      await document.exitFullscreen?.();
    }
  } catch {
    // Fullscreen may be blocked in headless or iframe contexts.
  }
}

function handleCanvasContextMenu(ev: MouseEvent): void {
  ev.preventDefault();
  contextMenu.value = { open: true, x: ev.clientX, y: ev.clientY };
}

function closeContextMenu(): void {
  if (contextMenu.value.open) {
    contextMenu.value = { open: false, x: 0, y: 0 };
  }
}

function handleWindowKeyDown(ev: KeyboardEvent): void {
  if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === 'f') {
    ev.preventDefault();
    searchPanelOpen.value = true;
    gridOverviewOpen.value = false;
    void ensureSearchIndexAndRun();
    return;
  }

  if (ev.key !== 'Escape') return;
  if (contextMenu.value.open) {
    closeContextMenu();
    return;
  }
  if (searchPanelOpen.value) {
    searchPanelOpen.value = false;
    redrawSearchOverlay();
    return;
  }
  if (gridOverviewOpen.value) {
    gridOverviewOpen.value = false;
    return;
  }
  if (activeTool.value === 'zoom-window') {
    activeTool.value = 'pan';
    windowZoomRect.value = null;
    viewer?.setTool('pan');
    return;
  }
  if (layerPanelOpen.value) {
    layerPanelOpen.value = false;
    return;
  }
  if (errorMessage.value) {
    errorMessage.value = null;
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
}

function handleWindowResize(): void {
  syncCameraSnapshot();
}

let colorSchemeQuery: MediaQueryList | null = null;
function handleSystemSchemeChange(ev: MediaQueryListEvent): void {
  systemPrefersDark.value = ev.matches;
  if (themePreference.value === 'system') {
    applyThemeToDocument();
  }
}

function handleStorageSync(ev: StorageEvent): void {
  if (ev.key !== THEME_STORAGE_KEY) return;
  themePreference.value =
    ev.newValue === 'dark' ||
    ev.newValue === 'light' ||
    ev.newValue === 'gray' ||
    ev.newValue === 'system'
      ? ev.newValue
      : 'dark';
  applyThemeToDocument();
}

watch(
  () => [searchPanelOpen.value, activeSearchIndex.value],
  async () => {
    await nextTick();
    redrawSearchOverlay();
  },
);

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
          pointerWorld.value = coords;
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
    } catch (err) {
      webglError.value = err instanceof Error ? err.message : String(err);
    }
  }

  window.addEventListener('keydown', handleWindowKeyDown);
  window.addEventListener('pointerdown', handleWindowPointerDown);
  window.addEventListener('storage', handleStorageSync);
  window.addEventListener('resize', handleWindowResize);
  document.addEventListener('fullscreenchange', handleFullscreenChange);

  if (typeof window.matchMedia === 'function') {
    colorSchemeQuery = window.matchMedia('(prefers-color-scheme: dark)');
    colorSchemeQuery.addEventListener?.('change', handleSystemSchemeChange);
  }
});

onUnmounted(() => {
  loadRequestSeq += 1;
  searchRequestSeq += 1;
  window.removeEventListener('keydown', handleWindowKeyDown);
  window.removeEventListener('pointerdown', handleWindowPointerDown);
  window.removeEventListener('storage', handleStorageSync);
  window.removeEventListener('resize', handleWindowResize);
  document.removeEventListener('fullscreenchange', handleFullscreenChange);
  colorSchemeQuery?.removeEventListener?.('change', handleSystemSchemeChange);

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
    class="workbench-root"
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
      accept=".dwg,.dxf,.png,.jpg,.jpeg,.bmp,.gif,*"
      aria-label="选择 DWG、DXF 图纸或关联光栅图片"
      data-testid="file-input"
      @change="handleFileInputChange"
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
    <main class="canvas-stage">
      <canvas
        ref="canvasRef"
        class="cad-canvas"
        :class="{ 'cursor-crosshair': activeTool === 'zoom-window' }"
        data-testid="cad-canvas"
        @contextmenu="handleCanvasContextMenu"
      ></canvas>

      <!-- Oriented CHR0 Search Highlight 2D Overlay Canvas -->
      <canvas
        ref="searchOverlayCanvasRef"
        class="search-overlay-canvas"
        :data-highlight-count="highlightDrawCount"
        data-testid="search-highlight-canvas"
        aria-hidden="true"
      ></canvas>

      <!-- Window-zoom selection overlay -->
      <div
        v-if="windowZoomRect"
        class="zoom-window-box"
        :style="{
          left: `${windowZoomRect.x}px`,
          top: `${windowZoomRect.y}px`,
          width: `${windowZoomRect.width}px`,
          height: `${windowZoomRect.height}px`,
        }"
        aria-hidden="true"
      ></div>

      <!-- Subtle empty-state onboarding capsule when no drawing is open -->
      <div
        v-if="!activeDrawing && !isLoadingDrawing && !gridOverviewOpen"
        class="empty-prompt"
        data-testid="empty-prompt"
      >
        <p class="empty-title">打开 DWG 或 DXF 图纸开始浏览</p>
        <p class="empty-sub">支持多图批量拖入、关联光栅配图、渐进瓦片加载与全文文字检索</p>
        <p v-if="webglError" class="empty-warning" data-testid="webgl-warning">
          WebGL2 不可用：{{ webglError }}
        </p>
        <button
          type="button"
          class="primary-btn"
          data-testid="empty-open-btn"
          @click="triggerFileDialog"
        >
          <RiFolderOpenLine class="icon-sm" aria-hidden="true" />
          <span>打开图纸</span>
        </button>
      </div>

      <!-- Drag-and-drop overlay -->
      <div v-if="isDragOver" class="drop-overlay" data-testid="drop-overlay" aria-hidden="true">
        <div class="drop-card">
          <RiFolderOpenLine class="icon-md" aria-hidden="true" />
          <span class="drop-label">释放文件以打开图纸或绑定关联光栅图</span>
        </div>
      </div>
    </main>

    <!-- Top Floating Capsule Row -->
    <header class="top-row">
      <div class="capsule left-capsule">
        <div class="brand-group">
          <span class="brand-name">xCAD</span>
          <span class="brand-version tabular-nums">v{{ SDK_VERSION.slice(0, 3) }}</span>
        </div>
        <span class="hairline-v" aria-hidden="true"></span>
        <button
          type="button"
          class="capsule-btn"
          data-testid="btn-open-drawing"
          @click="triggerFileDialog"
        >
          <RiFolderOpenLine class="icon-sm" aria-hidden="true" />
          <span>打开图纸</span>
        </button>
        <button
          type="button"
          class="capsule-btn"
          :class="{ 'is-active': gridOverviewOpen }"
          :aria-pressed="gridOverviewOpen"
          aria-label="切换视图"
          data-testid="btn-toggle-grid"
          @click="handleToggleGridOverview"
        >
          <RiLayoutGridLine class="icon-sm" aria-hidden="true" />
          <span class="btn-label-hide-xs">切换视图</span>
        </button>
      </div>

      <!-- Center Detached Multi-Drawing Tab Strip (B-01) -->
      <DrawingTabStrip
        :drawings="drawings"
        :active-doc-id="activeDocId"
        :tile-progress="tileProgress"
        @select="selectDrawing"
        @close="closeDrawing"
        @upload-missing-images="triggerCompanionUpload"
      />

      <div class="right-capsules">
        <div
          v-if="activeDrawing && activeDrawing.layouts.length > 0"
          class="capsule layout-capsule"
          role="group"
          aria-label="布局切换"
          data-testid="layout-switcher"
        >
          <button
            v-for="lay in activeDrawing.layouts"
            :key="lay.layoutId"
            type="button"
            class="capsule-btn"
            :class="{ 'is-active': lay.layoutId === activeLayoutId }"
            :aria-pressed="lay.layoutId === activeLayoutId"
            :data-testid="`layout-btn-${lay.name}`"
            @click="loadLayout(lay)"
          >
            {{ lay.name }}
          </button>
        </div>

        <button
          type="button"
          class="capsule capsule-btn"
          :class="{ 'is-active': layerPanelOpen }"
          aria-label="图层管理"
          :aria-expanded="layerPanelOpen"
          data-testid="btn-layer-manager"
          @click="layerPanelOpen = !layerPanelOpen"
        >
          <RiStackLine class="icon-sm" aria-hidden="true" />
          <span class="btn-label-hide-xs">图层管理</span>
          <span class="meta-count tabular-nums">{{ visibleLayerCount }}/{{ layers.length }}</span>
        </button>

        <button
          type="button"
          class="capsule capsule-btn"
          aria-label="显示设置"
          :aria-expanded="settingsOpen"
          data-testid="btn-display-settings"
          @click="openDisplaySettings"
        >
          <RiEqualizer2Line class="icon-sm" aria-hidden="true" />
          <span class="btn-label-hide-xs">显示设置</span>
        </button>
      </div>
    </header>

    <!-- Stage-2 Missing Companion Raster Images Action Banner -->
    <div
      v-if="activeDrawing && activeMissingImages.length > 0 && !gridOverviewOpen"
      class="missing-banner"
      role="status"
      data-testid="missing-images-banner"
    >
      <RiImageAddLine class="icon-sm missing-icon" aria-hidden="true" />
      <span class="missing-text">
        缺失 {{ activeMissingImages.length }} 张关联光栅图（{{ activeMissingImages.slice(0, 2).join('、') }}）
      </span>
      <button
        type="button"
        class="missing-action-btn"
        data-testid="btn-upload-missing-images"
        @click="triggerCompanionUpload(activeDrawing.docId)"
      >
        补传配图
      </button>
    </div>

    <!-- Non-blocking Error Notification Toast -->
    <div
      v-if="errorMessage"
      class="error-toast"
      role="alert"
      aria-live="assertive"
      data-testid="error-banner"
    >
      <RiErrorWarningLine class="icon-sm error-icon" aria-hidden="true" />
      <span class="error-text">{{ errorMessage }}</span>
      <button
        type="button"
        class="capsule-icon-btn"
        aria-label="关闭错误提示"
        data-testid="error-dismiss"
        @click="errorMessage = null"
      >
        <RiCloseLine class="icon-sm" aria-hidden="true" />
      </button>
    </div>

    <!-- Left Floating Vertical Tool Rail (M1 + M2d implemented controls ONLY) -->
    <nav class="left-rail" aria-label="画布工具栏" data-testid="left-tool-rail">
      <button
        type="button"
        class="rail-tile"
        data-testid="tool-fit"
        @click="handleFitExtents"
      >
        <RiAspectRatioLine class="icon-md" aria-hidden="true" />
        <span class="rail-label">全图显示</span>
      </button>
      <button
        type="button"
        class="rail-tile"
        :class="{ 'is-active': activeTool === 'zoom-window' }"
        :aria-pressed="activeTool === 'zoom-window'"
        data-testid="tool-zoom-window"
        @click="handleToggleZoomWindow"
      >
        <RiZoomInLine class="icon-md" aria-hidden="true" />
        <span class="rail-label">窗口放大</span>
      </button>
      <button
        type="button"
        class="rail-tile"
        :class="{ 'is-active': isFullscreen }"
        :aria-pressed="isFullscreen"
        data-testid="tool-fullscreen"
        @click="handleToggleFullscreen"
      >
        <RiFullscreenExitLine v-if="isFullscreen" class="icon-md" aria-hidden="true" />
        <RiFullscreenLine v-else class="icon-md" aria-hidden="true" />
        <span class="rail-label">{{ isFullscreen ? '退出全屏' : '全屏显示' }}</span>
      </button>
      <button
        type="button"
        class="rail-tile"
        :class="{ 'is-active': searchPanelOpen }"
        :aria-pressed="searchPanelOpen"
        data-testid="tool-search"
        @click="handleToggleSearchPanel"
      >
        <RiSearchLine class="icon-md" aria-hidden="true" />
        <span class="rail-label">搜索查找</span>
      </button>
    </nav>

    <!-- Bottom-Right Detached 4:3 Interactive Minimap (B-11) -->
    <MinimapOverlay
      :visible="showMinimap && Boolean(activeDrawing) && !gridOverviewOpen"
      :thumbnail-url="activeThumbnailUrl"
      :scene-extents="sceneExtents"
      :camera-view-bounds="cameraViewBounds"
      :theme="resolvedTheme"
      @navigate="handleMinimapNavigate"
    />

    <!-- Bottom Floating Coordinate & Telemetry Capsule -->
    <footer class="bottom-capsule" data-testid="status-capsule">
      <span class="telemetry-item tabular-nums" data-testid="coord-readout">
        <template v-if="pointerWorld">
          X {{ pointerWorld.x.toFixed(2) }} · Y {{ pointerWorld.y.toFixed(2) }}
        </template>
        <template v-else>X -- · Y --</template>
      </span>
      <span class="hairline-v" aria-hidden="true"></span>
      <span class="telemetry-item tabular-nums" data-testid="zoom-readout">
        {{ Math.round(zoomPercent) }}%
      </span>
      <template v-if="activeLayout">
        <span class="hairline-v hide-xs" aria-hidden="true"></span>
        <span class="telemetry-item hide-xs" data-testid="layout-readout">
          {{ activeLayout.name }}
        </span>
        <span class="hairline-v hide-xs" aria-hidden="true"></span>
        <span class="telemetry-item tabular-nums hide-xs" data-testid="prim-readout">
          {{ totalPrimitiveCount }} 图元
        </span>
      </template>
      <template v-if="tileProgress && tileProgress.totalTiles > 0">
        <span class="hairline-v hide-xs" aria-hidden="true"></span>
        <span class="telemetry-item tabular-nums hide-xs" data-testid="tile-progress-readout">
          瓦片 {{ tileProgress.mountedTiles }}/{{ tileProgress.totalTiles }}
        </span>
      </template>
      <span v-if="isLoadingDrawing" class="telemetry-status" data-testid="loading-indicator">
        加载中...
      </span>
    </footer>

    <!-- Adaptive Multi-Drawing/Layout Thumbnail Grid Overview (B-02) -->
    <GridOverviewPanel
      :open="gridOverviewOpen"
      :items="gridOverviewItems"
      @select="handleSelectGridItem"
      @close="gridOverviewOpen = false"
    />

    <!-- Floating Text Search Inspector (B-12) -->
    <TextSearchPanel
      :open="searchPanelOpen"
      :query="searchQuery"
      :case-sensitive="searchCaseSensitive"
      :loading-index="searchLoadingIndex"
      :searching="searchRunning"
      :index-error="searchIndexError"
      :results="searchResults"
      :active-result-index="activeSearchIndex"
      :has-active-drawing="Boolean(activeDrawing)"
      @close="searchPanelOpen = false"
      @update:query="handleSearchQueryUpdate"
      @update:case-sensitive="handleSearchCaseUpdate"
      @select-result="handleSelectSearchResult"
      @prev-result="handleStepSearchResult(-1)"
      @next-result="handleStepSearchResult(1)"
    />

    <!-- Floating Layer Manager Inspector -->
    <LayerPanel
      :open="layerPanelOpen"
      :layers="layers"
      :theme="resolvedTheme"
      @close="layerPanelOpen = false"
      @toggle-layer="handleToggleLayer"
      @show-all="handleShowAllLayers"
      @hide-all="handleHideAllLayers"
    />

    <!-- Native Modal Display Settings Dialog (B-07 / B-10) -->
    <DisplaySettingsDialog
      :open="settingsOpen"
      :theme-preference="themePreference"
      :resolved-theme="resolvedTheme"
      :show-lineweight="showLineweight"
      :lineweight-scale="lineweightScale"
      :show-text="showText"
      :show-minimap="showMinimap"
      :wasm-handshake="wasmHandshake"
      :wasm-error="wasmError"
      :server-health="serverHealth"
      :server-error="serverError"
      :webgl-error="webglError"
      :sdk-version="SDK_VERSION"
      @close="settingsOpen = false"
      @update:theme-preference="setThemePreference"
      @update:show-lineweight="setShowLineweight"
      @update:lineweight-scale="handleLineweightScaleInput"
      @commit-lineweight-scale="handleLineweightScaleCommit"
      @update:show-text="setShowText"
      @update:show-minimap="setShowMinimap"
    />

    <!-- Canvas Right-Click Context Menu -->
    <CanvasContextMenu
      :open="contextMenu.open"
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

<style scoped>
.workbench-root {
  position: relative;
  width: 100%;
  height: 100%;
  overflow: hidden;
  background: var(--color-background);
  color: var(--color-foreground);
  user-select: none;
}

.canvas-stage {
  position: relative;
  width: 100%;
  height: 100%;
}

.cad-canvas {
  display: block;
  width: 100%;
  height: 100%;
  cursor: grab;
  touch-action: none;
}

.cad-canvas:active {
  cursor: grabbing;
}

.cad-canvas.cursor-crosshair {
  cursor: crosshair;
}

.search-overlay-canvas {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  pointer-events: none;
  z-index: 12;
}

.zoom-window-box {
  position: fixed;
  pointer-events: none;
  z-index: 15;
  border: 1px dashed var(--color-accent);
  background: var(--color-surface);
  opacity: 0.45;
}

.empty-prompt {
  position: fixed;
  top: 50%;
  left: 50%;
  transform: translate(-50%, -50%);
  z-index: 15;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 8px;
  padding: 20px 24px;
  max-width: calc(100vw - 32px);
  text-align: center;
  background: var(--color-surface);
  backdrop-filter: blur(12px);
  border: 1px solid var(--color-border);
  border-radius: var(--radius-lg);
  box-shadow: var(--shadow-window);
}

.empty-title {
  margin: 0;
  font-size: var(--text-section);
  font-weight: var(--weight-medium);
  color: var(--color-foreground);
}

.empty-sub {
  margin: 0 0 6px;
  font-size: var(--text-body);
  color: var(--color-text-secondary);
}

.empty-warning {
  margin: 0 0 4px;
  font-size: var(--text-meta);
  color: var(--color-status-warning);
}

.drop-overlay {
  position: fixed;
  inset: 12px;
  z-index: 45;
  display: flex;
  align-items: center;
  justify-content: center;
  background: var(--color-surface);
  opacity: 0.94;
  border: 2px dashed var(--color-accent);
  border-radius: var(--radius-lg);
  pointer-events: none;
}

.drop-card {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  padding: 12px 18px;
  border: 1px solid var(--color-border);
  border-radius: var(--radius-md);
  background: var(--color-surface-elevated);
  color: var(--color-foreground);
  box-shadow: var(--shadow-window);
}

.drop-label {
  font-size: var(--text-section);
  font-weight: var(--weight-medium);
}

.primary-btn {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-height: 32px;
  padding: 6px 14px;
  border: 1px solid var(--color-accent);
  border-radius: var(--radius-sm);
  background: var(--color-accent);
  color: var(--color-accent-foreground);
  font-size: var(--text-control);
  font-weight: var(--weight-medium);
  cursor: pointer;
  transition: opacity var(--transition-fast);
}

.primary-btn:hover {
  opacity: 0.9;
}

.top-row {
  position: fixed;
  top: 12px;
  left: 12px;
  right: 12px;
  z-index: 20;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  pointer-events: none;
}

.capsule {
  pointer-events: auto;
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 4px;
  background: var(--color-surface);
  backdrop-filter: blur(12px);
  border: 1px solid var(--color-border);
  border-radius: var(--radius-md);
  box-shadow: var(--shadow-capsule);
}

.left-capsule {
  flex-shrink: 0;
}

.right-capsules {
  pointer-events: auto;
  display: flex;
  align-items: center;
  gap: 6px;
  flex-shrink: 0;
  min-width: 0;
}

.layout-capsule {
  overflow-x: auto;
  max-width: min(320px, calc(100vw - 160px));
  scrollbar-width: none;
}

.brand-group {
  display: inline-flex;
  align-items: baseline;
  gap: 5px;
  padding: 0 6px;
  flex-shrink: 0;
}

.brand-name {
  font-weight: var(--weight-medium);
  color: var(--color-foreground);
}

.brand-version {
  font-family: var(--font-mono);
  font-size: var(--text-meta);
  color: var(--color-text-secondary);
}

.hairline-v {
  width: 1px;
  height: 14px;
  background: var(--color-border);
  flex-shrink: 0;
}

.capsule-btn {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  min-height: 28px;
  padding: 4px 9px;
  border: none;
  background: transparent;
  color: var(--color-foreground);
  font-size: var(--text-control);
  border-radius: var(--radius-sm);
  cursor: pointer;
  white-space: nowrap;
  flex-shrink: 0;
  transition: background-color var(--transition-fast), color var(--transition-fast);
}

.capsule-btn:hover {
  background: var(--color-surface-hover);
}

.capsule-btn.is-active {
  background: var(--color-accent);
  color: var(--color-accent-foreground);
  font-weight: var(--weight-medium);
}

.capsule-btn.is-active .meta-count {
  color: var(--color-accent-foreground);
}

.capsule-icon-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 24px;
  min-height: 24px;
  border: none;
  background: transparent;
  color: var(--color-text-secondary);
  border-radius: var(--radius-sm);
  cursor: pointer;
}

.capsule-icon-btn:hover {
  background: var(--color-surface-hover);
  color: var(--color-foreground);
}

.meta-count {
  font-family: var(--font-mono);
  font-size: var(--text-meta);
  color: var(--color-text-secondary);
}

.missing-banner {
  position: fixed;
  top: 58px;
  left: 50%;
  transform: translateX(-50%);
  z-index: 25;
  display: inline-flex;
  align-items: center;
  gap: 8px;
  max-width: min(520px, calc(100vw - 24px));
  padding: 6px 10px;
  background: var(--color-surface-elevated);
  border: 1px solid var(--color-status-warning);
  border-radius: var(--radius-md);
  box-shadow: var(--shadow-capsule);
}

.missing-icon {
  color: var(--color-status-warning);
}

.missing-text {
  font-size: var(--text-control);
  color: var(--color-foreground);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.missing-action-btn {
  border: 1px solid var(--color-border);
  background: var(--color-surface-hover);
  color: var(--color-foreground);
  font-size: var(--text-meta);
  font-weight: var(--weight-medium);
  padding: 3px 8px;
  min-height: 24px;
  border-radius: var(--radius-sm);
  cursor: pointer;
  white-space: nowrap;
  flex-shrink: 0;
  transition: background-color var(--transition-fast);
}

.missing-action-btn:hover {
  background: var(--color-accent);
  color: var(--color-accent-foreground);
}

.error-toast {
  position: fixed;
  top: 60px;
  left: 50%;
  transform: translateX(-50%);
  z-index: 35;
  display: flex;
  align-items: center;
  gap: 8px;
  max-width: min(560px, calc(100vw - 24px));
  padding: 8px 12px;
  background: var(--color-surface-elevated);
  border: 1px solid var(--color-status-danger);
  border-radius: var(--radius-md);
  box-shadow: var(--shadow-window);
}

.error-icon {
  color: var(--color-status-danger);
}

.error-text {
  font-size: var(--text-control);
  color: var(--color-foreground);
  word-break: break-word;
}

.left-rail {
  position: fixed;
  left: 12px;
  top: 50%;
  transform: translateY(-50%);
  z-index: 20;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 2px;
  padding: 4px;
  background: var(--color-surface);
  backdrop-filter: blur(12px);
  border: 1px solid var(--color-border);
  border-radius: var(--radius-lg);
  box-shadow: var(--shadow-capsule);
}

.rail-tile {
  width: 60px;
  min-height: 48px;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 4px;
  padding: 6px 4px;
  border: none;
  background: transparent;
  color: var(--color-text-secondary);
  font-size: var(--text-meta);
  border-radius: var(--radius-sm);
  cursor: pointer;
  white-space: nowrap;
  transition: background-color var(--transition-fast), color var(--transition-fast);
}

.rail-label {
  white-space: nowrap;
}

.rail-tile:hover {
  background: var(--color-surface-hover);
  color: var(--color-foreground);
}

.rail-tile.is-active {
  background: var(--color-accent);
  color: var(--color-accent-foreground);
  font-weight: var(--weight-medium);
}

.bottom-capsule {
  position: fixed;
  bottom: 12px;
  left: 50%;
  transform: translateX(-50%);
  z-index: 20;
  display: inline-flex;
  align-items: center;
  gap: 10px;
  max-width: calc(100vw - 24px);
  padding: 6px 12px;
  background: var(--color-surface);
  backdrop-filter: blur(12px);
  border: 1px solid var(--color-border);
  border-radius: var(--radius-md);
  box-shadow: var(--shadow-capsule);
}

.telemetry-item {
  font-family: var(--font-mono);
  font-size: var(--text-meta);
  color: var(--color-foreground);
  white-space: nowrap;
}

.telemetry-status {
  font-size: var(--text-meta);
  color: var(--color-text-secondary);
  white-space: nowrap;
}

.icon-sm {
  width: 15px;
  height: 15px;
  flex-shrink: 0;
}

.icon-md {
  width: 18px;
  height: 18px;
  flex-shrink: 0;
}

.tabular-nums {
  font-variant-numeric: tabular-nums;
}

@media (max-width: 640px) {
  .top-row {
    top: 8px;
    left: 8px;
    right: 8px;
    flex-wrap: wrap;
    gap: 6px;
  }
  .left-capsule {
    max-width: 100%;
  }
  .right-capsules {
    max-width: 100%;
    flex-wrap: wrap;
  }
  .layout-capsule {
    max-width: calc(100vw - 120px);
  }
  .btn-label-hide-xs,
  .hide-xs {
    display: none;
  }
  .left-rail {
    left: 8px;
    padding: 3px;
  }
  .rail-tile {
    width: 56px;
    min-height: 44px;
    font-size: var(--text-meta);
    white-space: nowrap;
  }
  .bottom-capsule {
    bottom: 8px;
    gap: 8px;
    padding: 5px 10px;
  }
}
</style>
