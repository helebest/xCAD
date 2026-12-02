<script setup lang="ts">
import {
  RiCropLine,
  RiDownloadLine,
  RiLockLine,
  RiPrinterLine,
  RiRefreshLine,
} from '@remixicon/vue';
import { computed, onUnmounted, ref, watch } from 'vue';
import { Button } from './ui/button';
import { Dialog } from './ui/dialog';
import { Switch } from './ui/switch';
import { ToggleGroup, ToggleGroupItem } from './ui/toggle-group';

export type PrintExportScope = 'current' | 'extents' | 'window';
export type PrintExportPlotStyle = 'color' | 'monochrome';

export interface PrintExportRequest {
  scope: PrintExportScope;
  plotStyle: PrintExportPlotStyle;
  plottableOnly: boolean;
  includeMarkups: boolean;
  includeMeasurements: boolean;
  includeWatermark: boolean;
  maxDimension: number;
  windowBboxWcs?: readonly [number, number, number, number] | null;
}

export interface PrintExportPreviewResult {
  width: number;
  height: number;
  dataUrl: string;
  blob: Blob | null;
  watermarkApplied: boolean;
}

const props = withDefaults(
  defineProps<{
    open: boolean;
    docId?: string;
    revId?: string;
    docTitle?: string;
    layoutName?: string;
    watermarkEnabled?: boolean;
    watermarkEnforced?: boolean;
    windowCropBbox?: readonly [number, number, number, number] | null;
    capturePreview: (request: PrintExportRequest) => Promise<PrintExportPreviewResult>;
    onPrintTrigger?: (iframeWindow: Window) => void;
  }>(),
  {
    docId: '',
    revId: '',
    docTitle: '',
    layoutName: 'Model',
    watermarkEnabled: false,
    watermarkEnforced: false,
    windowCropBbox: null,
  },
);

const emit = defineEmits<{
  close: [];
  requestWindowCrop: [];
  exported: [
    payload: {
      action: 'download' | 'print';
      request: PrintExportRequest;
      width: number;
      height: number;
      watermarkApplied: boolean;
    },
  ];
}>();

const scope = ref<PrintExportScope>('current');
const plotStyle = ref<PrintExportPlotStyle>('color');
const maxDimension = ref<number>(1600);
const plottableOnly = ref<boolean>(true);
const includeMarkups = ref<boolean>(true);
const includeMeasurements = ref<boolean>(true);
const includeWatermark = ref<boolean>(Boolean(props.watermarkEnforced || props.watermarkEnabled));

const preview = ref<PrintExportPreviewResult | null>(null);
const loading = ref<boolean>(false);
const errorMsg = ref<string | null>(null);
const activePrintIframe = ref<HTMLIFrameElement | null>(null);
let captureSeq = 0;

const effectiveIncludeWatermark = computed<boolean>(
  () => props.watermarkEnforced || includeWatermark.value,
);

const windowCropSummary = computed<string>(() => {
  const b = props.windowCropBbox;
  if (!b) return '尚未框选区域';
  const w = Math.abs(b[2] - b[0]);
  const h = Math.abs(b[3] - b[1]);
  return `${w.toFixed(1)} × ${h.toFixed(1)}`;
});

const resolutionLabel = computed<string>(() => {
  if (!preview.value) return '等待预览';
  const styleText = plotStyle.value === 'monochrome' ? '黑白工程样式' : '原色输出';
  return `${preview.value.width} × ${preview.value.height} px · ${styleText}`;
});

function buildRequest(): PrintExportRequest {
  return {
    scope: scope.value,
    plotStyle: plotStyle.value,
    plottableOnly: plottableOnly.value,
    includeMarkups: includeMarkups.value,
    includeMeasurements: includeMeasurements.value,
    includeWatermark: effectiveIncludeWatermark.value,
    maxDimension: maxDimension.value,
    windowBboxWcs: scope.value === 'window' ? props.windowCropBbox : null,
  };
}

async function refreshPreview(): Promise<PrintExportPreviewResult | null> {
  if (!props.open) return null;
  const seq = (captureSeq += 1);
  if (scope.value === 'window' && !props.windowCropBbox) {
    loading.value = false;
    preview.value = null;
    errorMsg.value = null;
    return null;
  }
  loading.value = true;
  errorMsg.value = null;
  try {
    const result = await props.capturePreview(buildRequest());
    if (seq !== captureSeq) return null;
    preview.value = result;
    return result;
  } catch (err) {
    if (seq !== captureSeq) return null;
    errorMsg.value = err instanceof Error ? err.message : '生成打印预览失败';
    preview.value = null;
    return null;
  } finally {
    if (seq === captureSeq) {
      loading.value = false;
    }
  }
}

function handleScopeChange(val: string): void {
  if (val === 'current' || val === 'extents' || val === 'window') {
    scope.value = val;
    void refreshPreview();
  }
}

function handlePlotStyleChange(val: string): void {
  if (val === 'color' || val === 'monochrome') {
    plotStyle.value = val;
    void refreshPreview();
  }
}

function handleResolutionChange(val: string): void {
  const num = Number(val);
  if (num === 1600 || num === 2560 || num === 3840) {
    maxDimension.value = num;
    void refreshPreview();
  }
}

function handleWatermarkToggle(next: boolean): void {
  if (props.watermarkEnforced) {
    includeWatermark.value = true;
    return;
  }
  includeWatermark.value = next;
  void refreshPreview();
}

function sanitizeExportFilename(): string {
  const base = (props.docTitle || 'xcad-drawing')
    .replace(/\.[a-z0-9]{2,4}$/i, '')
    .replace(/[\\/:*?"<>|]/g, '_');
  const lay = (props.layoutName || 'Model').replace(/[\\/:*?"<>|]/g, '_');
  const suffix = plotStyle.value === 'monochrome' ? 'mono' : 'color';
  return `${base}-${lay}-${suffix}.png`;
}

async function handleDownloadPng(): Promise<void> {
  const req = buildRequest();
  const res = preview.value ?? (await refreshPreview());
  if (!res) return;

  const anchor = document.createElement('a');
  let objectUrl: string | null = null;
  if (res.blob && typeof URL.createObjectURL === 'function') {
    objectUrl = URL.createObjectURL(res.blob);
    anchor.href = objectUrl;
  } else {
    anchor.href = res.dataUrl;
  }
  anchor.download = sanitizeExportFilename();
  document.body.appendChild(anchor);
  anchor.click();
  anchor.remove();
  if (objectUrl && typeof URL.revokeObjectURL === 'function') {
    setTimeout(() => URL.revokeObjectURL(objectUrl!), 500);
  }

  emit('exported', {
    action: 'download',
    request: req,
    width: res.width,
    height: res.height,
    watermarkApplied: res.watermarkApplied,
  });
}

function cleanupPrintIframe(): void {
  if (activePrintIframe.value) {
    activePrintIframe.value.remove();
    activePrintIframe.value = null;
  }
}

async function handlePrint(): Promise<void> {
  const req = buildRequest();
  const res = preview.value ?? (await refreshPreview());
  if (!res || !res.dataUrl) return;

  cleanupPrintIframe();
  const iframe = document.createElement('iframe');
  iframe.setAttribute('aria-hidden', 'true');
  iframe.setAttribute('data-testid', 'xcad-print-iframe');
  iframe.style.position = 'fixed';
  iframe.style.width = '0';
  iframe.style.height = '0';
  iframe.style.border = '0';
  iframe.style.opacity = '0';
  iframe.style.pointerEvents = 'none';
  document.body.appendChild(iframe);
  activePrintIframe.value = iframe;

  const frameDoc = iframe.contentDocument;
  const frameWin = iframe.contentWindow;
  if (!frameDoc || !frameWin) {
    cleanupPrintIframe();
    return;
  }

  frameDoc.open();
  frameDoc.write('<!doctype html><html><head></head><body></body></html>');
  frameDoc.close();

  const titleEl = frameDoc.createElement('title');
  titleEl.textContent = `${props.docTitle || 'xCAD'} · ${props.layoutName || 'Model'}`;
  frameDoc.head.appendChild(titleEl);

  const styleEl = frameDoc.createElement('style');
  styleEl.textContent =
    '@page { margin: 8mm; } html, body { margin: 0; padding: 0; background: white; width: 100%; height: 100%; } img { display: block; max-width: 100%; max-height: 100vh; width: auto; height: auto; margin: 0 auto; object-fit: contain; }';
  frameDoc.head.appendChild(styleEl);

  const imgEl = frameDoc.createElement('img');
  imgEl.alt = titleEl.textContent;
  imgEl.src = res.dataUrl;
  frameDoc.body.appendChild(imgEl);

  const runPrint = () => {
    const prevFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    if (props.onPrintTrigger) {
      props.onPrintTrigger(frameWin);
    } else {
      frameWin.focus();
      frameWin.print();
      window.focus();
      prevFocus?.focus();
    }
    emit('exported', {
      action: 'print',
      request: req,
      width: res.width,
      height: res.height,
      watermarkApplied: res.watermarkApplied,
    });
    const cleanupTimer = setTimeout(() => cleanupPrintIframe(), 1500);
    frameWin.addEventListener(
      'afterprint',
      () => {
        clearTimeout(cleanupTimer);
        cleanupPrintIframe();
      },
      { once: true },
    );
  };

  try {
    if (typeof imgEl.decode === 'function') {
      await imgEl.decode();
    } else if (!imgEl.complete) {
      await new Promise<void>((resolve, reject) => {
        let settled = false;
        const onLoad = () => {
          if (settled) return;
          settled = true;
          resolve();
        };
        const onErr = () => {
          if (settled) return;
          settled = true;
          reject(new Error('Image load failed'));
        };
        imgEl.addEventListener('load', onLoad, { once: true });
        imgEl.addEventListener('error', onErr, { once: true });
        if (props.onPrintTrigger) {
          setTimeout(onLoad, 50);
        }
      });
    }
  } catch {
    cleanupPrintIframe();
    errorMsg.value = '打印图像解码失败，请重新生成预览后再试';
    return;
  }
  runPrint();
}

watch(
  () => [props.open, props.watermarkEnabled, props.watermarkEnforced] as const,
  ([isOpen, wmEnabled, wmEnforced], prev) => {
    const wasOpen = prev?.[0] ?? false;
    const prevWmEnabled = prev?.[1];
    const prevWmEnforced = prev?.[2];
    if (
      (isOpen && !wasOpen) ||
      wmEnabled !== prevWmEnabled ||
      wmEnforced !== prevWmEnforced
    ) {
      includeWatermark.value = Boolean(wmEnforced || wmEnabled);
    }
  },
  { immediate: true },
);

watch(
  () =>
    [
      props.open,
      props.docId,
      props.revId,
      props.layoutName,
      props.watermarkEnabled,
      props.watermarkEnforced,
      props.windowCropBbox,
    ] as const,
  ([isOpen, _docId, _revId, _layoutName, _wmEnabled, _wmEnforced, crop]) => {
    if (!isOpen) return;
    if (crop && scope.value === 'window') {
      void refreshPreview();
      return;
    }
    void refreshPreview();
  },
  { immediate: true },
);

watch([plottableOnly, includeMarkups, includeMeasurements], () => {
  if (props.open) {
    void refreshPreview();
  }
});

onUnmounted(() => {
  cleanupPrintIframe();
});
</script>

<template>
  <Dialog
    :open="props.open"
    title="导出与工程打印"
    title-id="print-export-dialog-title"
    close-label="关闭导出与打印对话框"
    close-test-id="print-export-close"
    class="w-[min(780px,calc(100vw-24px))] max-h-[calc(100dvh-28px)] overflow-y-auto xcad-scroller"
    data-testid="print-export-dialog"
    @close="emit('close')"
  >
    <div class="grid grid-cols-1 md:grid-cols-[minmax(0,1.15fr)_minmax(260px,0.85fr)] overflow-y-auto xcad-scroller">
      <!-- Live CAD Plot Sheet Preview -->
      <div class="flex flex-col border-b md:border-b-0 md:border-r border-border bg-background min-h-[260px]">
        <div class="flex items-center justify-between gap-2 px-4 py-2.5 border-b border-border bg-surface">
          <span class="text-control font-medium text-foreground truncate">
            {{ props.docTitle || '当前图纸' }} · {{ props.layoutName || 'Model' }}
          </span>
          <span
            class="font-mono text-meta text-text-secondary tabular-nums shrink-0"
            data-testid="print-preview-resolution"
          >
            {{ resolutionLabel }}
          </span>
        </div>

        <div class="flex-1 flex flex-col items-center justify-center gap-2 p-4 min-h-[220px]">
          <div
            v-if="errorMsg && !loading"
            class="text-control text-status-danger text-center"
            data-testid="print-preview-error"
          >
            {{ errorMsg }}
          </div>
          <img
            v-if="preview && !loading"
            :src="preview.dataUrl"
            alt="工程打印实时预览"
            class="max-w-full max-h-[340px] object-contain border border-border rounded-sm bg-surface"
            data-testid="print-preview-image"
          />
          <div
            v-else-if="loading"
            class="text-control text-text-secondary"
            data-testid="print-preview-loading"
          >
            正在离屏渲染高清出图预览…
          </div>
          <div
            v-else-if="!errorMsg"
            class="flex flex-col items-center gap-2 text-center text-control text-text-secondary"
            data-testid="print-preview-empty"
          >
            <span>请选择画布框选区域后生成裁剪预览</span>
          </div>
        </div>
      </div>

      <!-- Drafting Export & Plot Controls (1px hairline dividers, zero nested cards) -->
      <div class="flex flex-col bg-surface-elevated">
        <div class="flex flex-col gap-2 px-4 py-3 border-b border-border">
          <div class="text-body font-medium text-foreground">输出范围</div>
          <ToggleGroup
            :model-value="scope"
            label="选择输出范围"
            @update:model-value="handleScopeChange"
          >
            <ToggleGroupItem value="current" data-testid="print-scope-current">
              当前视口
            </ToggleGroupItem>
            <ToggleGroupItem value="extents" data-testid="print-scope-extents">
              全图范围
            </ToggleGroupItem>
            <ToggleGroupItem value="window" data-testid="print-scope-window">
              框选区域
            </ToggleGroupItem>
          </ToggleGroup>

          <div
            v-if="scope === 'window'"
            class="flex items-center justify-between gap-2 pt-1"
          >
            <span class="font-mono text-meta text-text-secondary tabular-nums">
              {{ windowCropSummary }}
            </span>
            <Button
              type="button"
              variant="outline"
              size="sm"
              data-testid="btn-pick-print-window"
              @click="emit('requestWindowCrop')"
            >
              <RiCropLine class="w-3.5 h-3.5" aria-hidden="true" />
              <span>在画布拉框</span>
            </Button>
          </div>
        </div>

        <div class="flex flex-col gap-2 px-4 py-3 border-b border-border">
          <div class="flex flex-col gap-0.5">
            <div class="text-body font-medium text-foreground">打印样式</div>
            <div class="text-meta text-text-secondary">
              黑白样式自动切换纯白纸底、纯黑矢量与连续灰度光栅
            </div>
          </div>
          <ToggleGroup
            :model-value="plotStyle"
            label="选择打印样式"
            @update:model-value="handlePlotStyleChange"
          >
            <ToggleGroupItem value="color" data-testid="print-style-color">
              原色输出
            </ToggleGroupItem>
            <ToggleGroupItem value="monochrome" data-testid="print-style-monochrome">
              黑白工程样式
            </ToggleGroupItem>
          </ToggleGroup>
        </div>

        <div class="flex flex-col gap-2 px-4 py-3 border-b border-border">
          <div class="text-body font-medium text-foreground">输出分辨率</div>
          <ToggleGroup
            :model-value="String(maxDimension)"
            label="选择输出分辨率"
            @update:model-value="handleResolutionChange"
          >
            <ToggleGroupItem value="1600" data-testid="print-res-1600">
              标准 1600px
            </ToggleGroupItem>
            <ToggleGroupItem value="2560" data-testid="print-res-2560">
              高清 2560px
            </ToggleGroupItem>
            <ToggleGroupItem value="3840" data-testid="print-res-3840">
              超清 3840px
            </ToggleGroupItem>
          </ToggleGroup>
        </div>

        <div class="flex items-center justify-between gap-3 px-4 py-2.5 border-b border-border">
          <div class="flex flex-col gap-0.5">
            <label for="toggle-print-plottable" class="text-control font-medium text-foreground">
              仅打印可打印图层
            </label>
            <span class="text-meta text-text-secondary">自动过滤 Defpoints 等非打印图层</span>
          </div>
          <Switch
            id="toggle-print-plottable"
            :model-value="plottableOnly"
            data-testid="toggle-print-plottable"
            @update:model-value="plottableOnly = $event"
          />
        </div>

        <div class="flex items-center justify-between gap-3 px-4 py-2.5 border-b border-border">
          <label for="toggle-print-markups" class="text-control font-medium text-foreground">
            包含审图批注
          </label>
          <Switch
            id="toggle-print-markups"
            :model-value="includeMarkups"
            data-testid="toggle-print-markups"
            @update:model-value="includeMarkups = $event"
          />
        </div>

        <div class="flex items-center justify-between gap-3 px-4 py-2.5 border-b border-border">
          <label for="toggle-print-measurements" class="text-control font-medium text-foreground">
            包含精度测量
          </label>
          <Switch
            id="toggle-print-measurements"
            :model-value="includeMeasurements"
            data-testid="toggle-print-measurements"
            @update:model-value="includeMeasurements = $event"
          />
        </div>

        <div class="flex items-center justify-between gap-3 px-4 py-2.5">
          <div class="flex flex-col gap-0.5">
            <label for="toggle-print-watermark" class="text-control font-medium text-foreground">
              叠加防截屏水印
            </label>
            <span
              v-if="props.watermarkEnforced"
              class="inline-flex items-center gap-1 text-meta text-status-warning"
              data-testid="print-watermark-enforced-note"
            >
              <RiLockLine class="w-3 h-3 shrink-0" aria-hidden="true" />
              <span>服务端强制锁定，不可关闭</span>
            </span>
          </div>
          <Switch
            id="toggle-print-watermark"
            :model-value="effectiveIncludeWatermark"
            :disabled="props.watermarkEnforced"
            data-testid="toggle-print-watermark"
            @update:model-value="handleWatermarkToggle"
          />
        </div>
      </div>
    </div>

    <div class="flex flex-wrap items-center justify-between gap-2 px-4 py-3 border-t border-border bg-surface">
      <Button
        type="button"
        variant="ghost"
        size="md"
        :disabled="loading"
        data-testid="btn-refresh-print-preview"
        @click="void refreshPreview()"
      >
        <RiRefreshLine class="w-4 h-4" aria-hidden="true" />
        <span>刷新预览</span>
      </Button>

      <div class="flex items-center gap-2">
        <Button
          type="button"
          variant="outline"
          size="md"
          :disabled="loading || !preview"
          data-testid="btn-download-png"
          @click="void handleDownloadPng()"
        >
          <RiDownloadLine class="w-4 h-4" aria-hidden="true" />
          <span>下载 PNG</span>
        </Button>

        <Button
          type="button"
          variant="primary"
          size="md"
          :disabled="loading || !preview"
          data-testid="btn-trigger-print"
          @click="void handlePrint()"
        >
          <RiPrinterLine class="w-4 h-4" aria-hidden="true" />
          <span>浏览器打印</span>
        </Button>
      </div>
    </div>
  </Dialog>
</template>
