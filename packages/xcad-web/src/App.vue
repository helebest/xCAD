<script setup lang="ts">
import {
  RiAspectRatioLine,
  RiCloseLine,
  RiEqualizer2Line,
  RiErrorWarningLine,
  RiFile3Line,
  RiFolderOpenLine,
  RiFullscreenExitLine,
  RiFullscreenLine,
  RiStackLine,
  RiZoomInLine,
} from '@remixicon/vue';
import {
  SDK_VERSION,
  XCadClient,
  XCadViewer,
  type BackgroundTheme,
  type DrawingDetailDto,
  type HealthStatus,
  type LayoutDto,
  type ScreenRect,
  type ViewerLayerState,
  type ViewerSceneSummary,
  type ViewerTool,
  type WorldCoords,
} from '@xcad/sdk';
import { computed, onMounted, onUnmounted, ref } from 'vue';
import CanvasContextMenu from './components/CanvasContextMenu.vue';
import DisplaySettingsDialog, { type ThemePreference } from './components/DisplaySettingsDialog.vue';
import LayerPanel from './components/LayerPanel.vue';

const THEME_STORAGE_KEY = 'xcad-color-scheme';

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
const fileInputRef = ref<HTMLInputElement | null>(null);
let viewer: XCadViewer | null = null;
let loadRequestSeq = 0;

// Diagnostics & runtime status
const wasmHandshake = ref<string>('检测中');
const wasmError = ref<string | null>(null);
const serverHealth = ref<HealthStatus | null>(null);
const serverError = ref<string | null>(null);
const webglError = ref<string | null>(null);
const errorMessage = ref<string | null>(null);
const isLoadingDrawing = ref<boolean>(false);

// Drawings, layouts, layers
const drawings = ref<DrawingDetailDto[]>([]);
const activeDocId = ref<string | null>(null);
const activeLayoutId = ref<string | null>(null);
const layers = ref<ViewerLayerState[]>([]);
const sceneSummary = ref<ViewerSceneSummary | null>(null);

// UI overlays & tools
const layerPanelOpen = ref<boolean>(false);
const settingsOpen = ref<boolean>(false);
const activeTool = ref<ViewerTool>('pan');
const isFullscreen = ref<boolean>(false);
const showLineweight = ref<boolean>(true);
const windowZoomRect = ref<ScreenRect | null>(null);
const contextMenu = ref<{ open: boolean; x: number; y: number }>({ open: false, x: 0, y: 0 });

// Telemetry (`null` before pointer enters canvas -> renders `X -- · Y --`)
const pointerWorld = ref<WorldCoords | null>(null);
const zoomPercent = ref<number>(100);

// Color scheme state (persists explicit 'dark' | 'light' | 'system' in localStorage)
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

const visibleLayerCount = computed(() => layers.value.filter((l) => l.runtimeVisible).length);
const totalPrimitiveCount = computed(() => {
  const counts = sceneSummary.value?.counts;
  if (!counts) return 0;
  return counts.lines + counts.tris + counts.texts;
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
    if (saved === 'dark' || saved === 'light' || saved === 'system') return saved;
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
  }
}

function setThemePreference(next: ThemePreference): void {
  themePreference.value = next;
  applyThemeToDocument();
}

function toggleBackgroundTheme(): void {
  setThemePreference(resolvedTheme.value === 'dark' ? 'light' : 'dark');
}

function setShowLineweight(next: boolean): void {
  showLineweight.value = next;
  if (viewer && !viewer.isDisposed()) {
    viewer.setShowLineweight(next);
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

async function handleFileInputChange(ev: Event): Promise<void> {
  const input = ev.target as HTMLInputElement;
  const file = input.files?.[0];
  input.value = '';
  if (!file) return;
  await uploadAndOpenFile(file);
}

/**
 * Fetches a layout XCF stream and uploads it to the WebGL2 viewer behind a monotonic
 * request token. Commits `activeDocId`, `activeLayoutId`, `sceneSummary`, and `layers`
 * atomically ONLY if this request is still the latest and succeeds cleanly.
 */
async function activateDrawingLayout(
  docId: string,
  layout: LayoutDto,
  reqId: number,
): Promise<boolean> {
  const xcfBuffer = await client.fetchLayoutXcf(layout.xcfUrl);
  if (reqId !== loadRequestSeq) return false;

  if (viewer && !viewer.isDisposed()) {
    const summary = await viewer.loadXcfBuffer(xcfBuffer);
    if (reqId !== loadRequestSeq) return false;
    activeDocId.value = docId;
    activeLayoutId.value = layout.layoutId;
    sceneSummary.value = summary;
    layers.value = summary.layers.map((l) => ({ ...l }));
    return true;
  }

  // Headless / no-WebGL2 fallback: still commit selection atomically after fetch succeeds,
  // while keeping `webglError` surfaced in UI diagnostics.
  if (reqId !== loadRequestSeq) return false;
  activeDocId.value = docId;
  activeLayoutId.value = layout.layoutId;
  return true;
}

async function uploadAndOpenFile(file: File): Promise<void> {
  const reqId = ++loadRequestSeq;
  errorMessage.value = null;
  isLoadingDrawing.value = true;
  try {
    const detail = await client.uploadDrawing(file, file.name);
    if (reqId !== loadRequestSeq) return;

    const existingIdx = drawings.value.findIndex((d) => d.docId === detail.docId);
    if (existingIdx >= 0) {
      drawings.value.splice(existingIdx, 1, detail);
    } else {
      drawings.value.unshift(detail);
    }

    const initialLayout = detail.layouts.find((l) => !l.isPaper) ?? detail.layouts[0] ?? null;
    if (initialLayout) {
      await activateDrawingLayout(detail.docId, initialLayout, reqId);
    } else if (reqId === loadRequestSeq) {
      activeDocId.value = detail.docId;
      activeLayoutId.value = null;
    }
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

async function selectDrawing(doc: DrawingDetailDto): Promise<void> {
  if (doc.docId === activeDocId.value) return;
  const initialLayout = doc.layouts.find((l) => !l.isPaper) ?? doc.layouts[0] ?? null;
  if (!initialLayout) return;

  const reqId = ++loadRequestSeq;
  errorMessage.value = null;
  isLoadingDrawing.value = true;
  try {
    await activateDrawingLayout(doc.docId, initialLayout, reqId);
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

async function loadLayout(layout: LayoutDto): Promise<void> {
  const docId = activeDocId.value;
  if (!docId || layout.layoutId === activeLayoutId.value) return;

  const reqId = ++loadRequestSeq;
  errorMessage.value = null;
  isLoadingDrawing.value = true;
  try {
    await activateDrawingLayout(docId, layout, reqId);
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
  if (ev.key !== 'Escape') return;
  if (contextMenu.value.open) {
    closeContextMenu();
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
    ev.newValue === 'dark' || ev.newValue === 'light' || ev.newValue === 'system'
      ? ev.newValue
      : 'dark';
  applyThemeToDocument();
}

onMounted(() => {
  applyThemeToDocument();
  void refreshDiagnostics();

  if (canvasRef.value) {
    try {
      viewer = new XCadViewer(canvasRef.value, {
        theme: resolvedTheme.value,
        showLineweight: showLineweight.value,
        preserveDrawingBuffer: true,
        onPointerMove: (coords) => {
          pointerWorld.value = coords;
        },
        onCameraChange: (pct) => {
          zoomPercent.value = pct;
        },
        onToolChange: (tool) => {
          activeTool.value = tool;
        },
        onWindowZoomChange: (rect) => {
          windowZoomRect.value = rect;
        },
      });
    } catch (err) {
      webglError.value = err instanceof Error ? err.message : String(err);
    }
  }

  window.addEventListener('keydown', handleWindowKeyDown);
  window.addEventListener('pointerdown', handleWindowPointerDown);
  window.addEventListener('storage', handleStorageSync);
  document.addEventListener('fullscreenchange', handleFullscreenChange);

  if (typeof window.matchMedia === 'function') {
    colorSchemeQuery = window.matchMedia('(prefers-color-scheme: dark)');
    colorSchemeQuery.addEventListener?.('change', handleSystemSchemeChange);
  }
});

onUnmounted(() => {
  loadRequestSeq += 1;
  window.removeEventListener('keydown', handleWindowKeyDown);
  window.removeEventListener('pointerdown', handleWindowPointerDown);
  window.removeEventListener('storage', handleStorageSync);
  document.removeEventListener('fullscreenchange', handleFullscreenChange);
  colorSchemeQuery?.removeEventListener?.('change', handleSystemSchemeChange);

  viewer?.dispose();
  viewer = null;

  if (ownedClient) {
    client.dispose();
  }
});
</script>

<template>
  <div class="workbench-root">
    <input
      ref="fileInputRef"
      type="file"
      class="visually-hidden"
      accept=".dwg,.dxf,*"
      aria-label="选择 DWG 或 DXF 图纸文件"
      data-testid="file-input"
      @change="handleFileInputChange"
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
      <div v-if="!activeDrawing && !isLoadingDrawing" class="empty-prompt" data-testid="empty-prompt">
        <p class="empty-title">打开 DWG 或 DXF 图纸开始浏览</p>
        <p class="empty-sub">支持 WebGL2 硬件加速渲染、视口裁剪与图层即时切换</p>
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

        <template v-if="drawings.length > 0">
          <span class="hairline-v" aria-hidden="true"></span>
          <div class="doc-tabs" role="tablist" aria-label="已打开图纸">
            <button
              v-for="doc in drawings"
              :key="doc.docId"
              type="button"
              role="tab"
              class="capsule-btn doc-tab"
              :class="{ 'is-active': doc.docId === activeDocId }"
              :aria-selected="doc.docId === activeDocId"
              :title="doc.title"
              :data-testid="`doc-tab-${doc.docId}`"
              @click="selectDrawing(doc)"
            >
              <RiFile3Line class="icon-sm" aria-hidden="true" />
              <span class="doc-tab-label">{{ doc.title }}</span>
            </button>
          </div>
        </template>
      </div>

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

    <!-- Left Floating Vertical Tool Rail (M1 implemented controls ONLY) -->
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
    </nav>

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
      <span v-if="isLoadingDrawing" class="telemetry-status" data-testid="loading-indicator">
        加载中...
      </span>
    </footer>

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

    <!-- Native Modal Display Settings Dialog -->
    <DisplaySettingsDialog
      :open="settingsOpen"
      :theme-preference="themePreference"
      :resolved-theme="resolvedTheme"
      :show-lineweight="showLineweight"
      :wasm-handshake="wasmHandshake"
      :wasm-error="wasmError"
      :server-health="serverHealth"
      :server-error="serverError"
      :webgl-error="webglError"
      :sdk-version="SDK_VERSION"
      @close="settingsOpen = false"
      @update:theme-preference="setThemePreference"
      @update:show-lineweight="setShowLineweight"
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
  min-width: 0;
  max-width: 55vw;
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
  max-width: min(360px, calc(100vw - 160px));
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

.doc-tabs {
  display: flex;
  align-items: center;
  gap: 2px;
  overflow-x: auto;
  min-width: 0;
  scrollbar-width: none;
}

.doc-tab {
  max-width: 180px;
}

.doc-tab-label {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.meta-count {
  font-family: var(--font-mono);
  font-size: var(--text-meta);
  color: var(--color-text-secondary);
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

@media (max-width: 1024px) {
  .left-capsule {
    max-width: 48vw;
  }
  .doc-tab {
    max-width: 128px;
  }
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
