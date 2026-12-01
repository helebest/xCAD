<script setup lang="ts">
import {
  RiAddLine,
  RiArrowLeftSLine,
  RiArrowRightSLine,
  RiContrast2Line,
  RiCrosshair2Line,
  RiDeleteBinLine,
  RiFolderOpenLine,
  RiPaletteLine,
  RiRefreshLine,
} from '@remixicon/vue';
import {
  MAX_OVERLAY_SHEETS,
  type DiffVisibilityToggles,
  type SheetAlignmentTransform,
} from '@xcad/sdk';
import { computed, ref, watch } from 'vue';
import {
  SHEET_TINT_BG_CLASSES,
  type CompareSheetOption,
} from '../compare-overlay-ui';
import { Badge } from './ui/badge';
import { Button, IconButton } from './ui/button';
import { FloatingPanel } from './ui/floating-panel';
import { ScrollArea } from './ui/scroll-area';
import { Select } from './ui/select';
import { Slider } from './ui/slider';
import { Switch } from './ui/switch';
import { Tabs, TabsContent, TabsList, TabsTrigger } from './ui/tabs';

export interface OverlaySheetUiEntry {
  sceneKey: string;
  label: string;
  visible: boolean;
  opacity: number;
  tinted: boolean;
  tintIndex: number;
  alignment: SheetAlignmentTransform;
}

const props = withDefaults(
  defineProps<{
    open: boolean;
    activeTab: 'diff' | 'overlay';
    availableSheets: readonly CompareSheetOption[];
    baseSceneKey: string;
    targetSceneKey: string;
    diffAlignment: SheetAlignmentTransform;
    requiresManualRegistration?: boolean;
    registrationError?: string | null;
    visibility: DiffVisibilityToggles;
    curtainEnabled: boolean;
    hotspotCount: number;
    activeHotspotIndex: number;
    tilesSyncing?: boolean;
    overlaySheets: readonly OverlaySheetUiEntry[];
    vramWarning?: string | null;
  }>(),
  {
    requiresManualRegistration: false,
    registrationError: null,
    tilesSyncing: false,
    vramWarning: null,
  },
);

const emit = defineEmits<{
  close: [];
  'update:activeTab': [tab: 'diff' | 'overlay'];
  'update:baseSceneKey': [sceneKey: string];
  'update:targetSceneKey': [sceneKey: string];
  openCompareFile: [];
  startRegistration: [targetSceneKey: string];
  resetAlignment: [];
  'update:visibility': [value: DiffVisibilityToggles];
  'update:curtainEnabled': [value: boolean];
  prevHotspot: [];
  nextHotspot: [];
  refreshHotspots: [];
  addOverlaySheet: [sceneKey: string];
  removeOverlaySheet: [index: number];
  setOverlayVisible: [index: number, visible: boolean];
  setOverlayOpacity: [index: number, opacity: number];
  toggleOverlayTint: [index: number];
  exitCompare: [];
}>();

const sheetSelectOptions = computed(() =>
  props.availableSheets.map((s) => ({
    value: s.sceneKey,
    label: s.label,
  })),
);

const overlayAddOptions = computed(() => {
  const activeSet = new Set(props.overlaySheets.map((s) => s.sceneKey));
  return props.availableSheets
    .filter((s) => !activeSet.has(s.sceneKey))
    .map((s) => ({ value: s.sceneKey, label: s.label }));
});

const selectedAddSceneKey = ref('');

watch(
  overlayAddOptions,
  (opts) => {
    if (opts.length === 0) {
      selectedAddSceneKey.value = '';
      return;
    }
    if (!opts.some((o) => o.value === selectedAddSceneKey.value)) {
      selectedAddSceneKey.value = opts[0]!.value;
    }
  },
  { immediate: true },
);

const canAddOverlay = computed(
  () =>
    props.overlaySheets.length < MAX_OVERLAY_SHEETS &&
    selectedAddSceneKey.value.length > 0,
);

const alignmentSummary = computed(() => {
  const dx = props.diffAlignment.translationWcs[0];
  const dy = props.diffAlignment.translationWcs[1];
  const deg = (props.diffAlignment.rotationRad * 180) / Math.PI;
  const scale = props.diffAlignment.scale;
  return {
    dx: dx.toFixed(2),
    dy: dy.toFixed(2),
    deg: `${deg.toFixed(2)}°`,
    scale: scale.toFixed(4),
  };
});

function handleTabChange(val: string): void {
  if (val === 'diff' || val === 'overlay') {
    emit('update:activeTab', val);
  }
}

function updateVis(key: keyof DiffVisibilityToggles, val: boolean): void {
  emit('update:visibility', {
    ...props.visibility,
    [key]: val,
  });
}

function handleAddOverlay(): void {
  if (!canAddOverlay.value) return;
  emit('addOverlaySheet', selectedAddSceneKey.value);
}

function tintDotClass(tintIndex: number): string {
  const idx = ((Math.trunc(tintIndex) % 4) + 4) % 4;
  return SHEET_TINT_BG_CLASSES[idx]!;
}
</script>

<template>
  <FloatingPanel
    :open="open"
    title="图纸对比与叠图"
    title-id="compare-panel-title"
    close-label="关闭图纸对比"
    close-test-id="compare-panel-close"
    placement="top-right"
    data-testid="compare-overlay-panel"
    @close="emit('close')"
  >
    <template #icon>
      <RiContrast2Line class="w-[15px] h-[15px] text-text-secondary shrink-0" aria-hidden="true" />
    </template>

    <template #actions>
      <Button
        variant="subtle"
        size="sm"
        class="px-1.5 min-w-0 min-h-6"
        data-testid="btn-compare-exit-panel"
        @click="emit('exitCompare')"
      >
        退出
      </Button>
    </template>

    <Tabs
      :model-value="activeTab"
      class="flex-1 min-h-0"
      @update:model-value="handleTabChange"
    >
      <div class="px-2.5 pt-2 pb-1.5 border-b border-border shrink-0">
        <TabsList class="w-full grid grid-cols-2">
          <TabsTrigger value="diff" data-testid="compare-tab-diff">
            版本对比
          </TabsTrigger>
          <TabsTrigger value="overlay" data-testid="compare-tab-overlay">
            多图叠图
          </TabsTrigger>
        </TabsList>
      </div>

      <ScrollArea class="flex-1 min-h-0">
        <TabsContent value="diff" class="p-2.5 flex flex-col gap-2.5">
          <div class="flex flex-col gap-1.5">
            <div class="flex items-center justify-between gap-2">
              <span class="text-meta text-text-secondary">对比图纸对</span>
              <Button
                variant="subtle"
                size="sm"
                class="px-1.5 min-w-0 min-h-6 gap-1"
                data-testid="btn-compare-open-file"
                @click="emit('openCompareFile')"
              >
                <RiFolderOpenLine class="w-[13px] h-[13px] shrink-0" aria-hidden="true" />
                <span>打开图纸</span>
              </Button>
            </div>

            <label class="flex flex-col gap-1">
              <span class="text-meta text-text-secondary">基准图 (A)</span>
              <Select
                :model-value="baseSceneKey"
                :options="sheetSelectOptions"
                :disabled="sheetSelectOptions.length === 0"
                class="w-full"
                aria-label="选择基准图"
                data-testid="compare-base-select"
                @update:model-value="emit('update:baseSceneKey', $event)"
              />
            </label>

            <label class="flex flex-col gap-1">
              <span class="text-meta text-text-secondary">对比图 (B)</span>
              <Select
                :model-value="targetSceneKey"
                :options="sheetSelectOptions"
                :disabled="sheetSelectOptions.length === 0"
                class="w-full"
                aria-label="选择对比图"
                data-testid="compare-target-select"
                @update:model-value="emit('update:targetSceneKey', $event)"
              />
            </label>
          </div>

          <div class="flex flex-col gap-1.5 pt-2 border-t border-border">
            <div class="flex items-center justify-between gap-2">
              <span class="text-meta text-text-secondary">坐标配准 (T_align)</span>
              <div class="inline-flex items-center gap-1">
                <Button
                  variant="subtle"
                  size="sm"
                  class="px-1.5 min-w-0 min-h-6 gap-1"
                  :disabled="!baseSceneKey || !targetSceneKey || baseSceneKey === targetSceneKey"
                  data-testid="btn-compare-register-2pt"
                  @click="emit('startRegistration', targetSceneKey)"
                >
                  <RiCrosshair2Line class="w-[13px] h-[13px] shrink-0" aria-hidden="true" />
                  <span>两点配准</span>
                </Button>
                <IconButton
                  label="重置自动对齐"
                  class="w-6 h-6"
                  :disabled="!baseSceneKey || !targetSceneKey"
                  data-testid="btn-compare-reset-align"
                  @click="emit('resetAlignment')"
                >
                  <RiRefreshLine class="w-[13px] h-[13px]" aria-hidden="true" />
                </IconButton>
              </div>
            </div>

            <div
              class="grid grid-cols-2 gap-x-2 gap-y-0.5 px-2 py-1.5 rounded-sm bg-background border border-border font-mono text-meta text-foreground tabular-nums"
              data-testid="compare-alignment-telemetry"
            >
              <span>ΔX: {{ alignmentSummary.dx }}</span>
              <span>ΔY: {{ alignmentSummary.dy }}</span>
              <span>θ: {{ alignmentSummary.deg }}</span>
              <span>s: {{ alignmentSummary.scale }}</span>
            </div>

            <div
              v-if="requiresManualRegistration"
              class="px-2 py-1.5 rounded-sm border border-status-warning bg-background text-meta text-status-warning"
              data-testid="compare-manual-reg-hint"
            >
              检测到跨空间或包围盒差异较大，建议使用「两点配准」拾取公共基点对齐。
            </div>

            <div
              v-if="registrationError"
              role="alert"
              class="px-2 py-1.5 rounded-sm border border-status-danger bg-background text-meta text-status-danger"
              data-testid="compare-reg-error"
            >
              {{ registrationError }}
            </div>
          </div>

          <div class="flex flex-col gap-1.5 pt-2 border-t border-border">
            <span class="text-meta text-text-secondary">差异显隐通道</span>
            <label class="flex items-center justify-between gap-2 text-control text-foreground cursor-pointer">
              <span class="inline-flex items-center gap-1.5">
                <span class="w-2.5 h-2.5 rounded-sm bg-diff-added shrink-0" aria-hidden="true" />
                <span>新增 (仅对比图 B)</span>
              </span>
              <Switch
                :model-value="visibility.added"
                aria-label="显示新增差异"
                data-testid="toggle-diff-added"
                @update:model-value="updateVis('added', $event)"
              />
            </label>
            <label class="flex items-center justify-between gap-2 text-control text-foreground cursor-pointer">
              <span class="inline-flex items-center gap-1.5">
                <span class="w-2.5 h-2.5 rounded-sm bg-diff-removed shrink-0" aria-hidden="true" />
                <span>删除 (仅基准图 A)</span>
              </span>
              <Switch
                :model-value="visibility.removed"
                aria-label="显示删除差异"
                data-testid="toggle-diff-removed"
                @update:model-value="updateVis('removed', $event)"
              />
            </label>
            <label class="flex items-center justify-between gap-2 text-control text-foreground cursor-pointer">
              <span class="inline-flex items-center gap-1.5">
                <span class="w-2.5 h-2.5 rounded-sm bg-diff-unchanged shrink-0" aria-hidden="true" />
                <span>未变 (重合底图)</span>
              </span>
              <Switch
                :model-value="visibility.unchanged"
                aria-label="显示未变图元"
                data-testid="toggle-diff-unchanged"
                @update:model-value="updateVis('unchanged', $event)"
              />
            </label>
          </div>

          <div class="flex items-center justify-between gap-2 pt-2 border-t border-border">
            <div class="flex flex-col">
              <span class="text-control text-foreground">分屏卷帘对比</span>
              <span class="text-meta text-text-secondary">拖动垂直分隔线对比基准与新版</span>
            </div>
            <Switch
              :model-value="curtainEnabled"
              aria-label="开启分屏卷帘"
              data-testid="toggle-diff-curtain"
              @update:model-value="emit('update:curtainEnabled', $event)"
            />
          </div>

          <div class="flex flex-col gap-1.5 pt-2 border-t border-border">
            <div class="flex items-center justify-between gap-2">
              <span class="text-meta text-text-secondary">差异热区导航</span>
              <div class="inline-flex items-center gap-1">
                <Badge mono data-testid="hotspot-count-badge">
                  共 {{ hotspotCount }} 处
                </Badge>
                <IconButton
                  label="刷新差异热区"
                  class="w-6 h-6"
                  data-testid="btn-hotspot-refresh"
                  @click="emit('refreshHotspots')"
                >
                  <RiRefreshLine class="w-[13px] h-[13px]" aria-hidden="true" />
                </IconButton>
              </div>
            </div>

            <div class="flex items-center justify-between gap-1.5">
              <Button
                variant="subtle"
                size="sm"
                class="flex-1 min-h-7 gap-1"
                :disabled="hotspotCount === 0"
                data-testid="btn-hotspot-prev"
                @click="emit('prevHotspot')"
              >
                <RiArrowLeftSLine class="w-[14px] h-[14px]" aria-hidden="true" />
                <span>上一处</span>
              </Button>
              <span
                class="min-w-[44px] text-center font-mono text-meta text-text-secondary tabular-nums"
                data-testid="hotspot-index-readout"
              >
                {{ hotspotCount > 0 && activeHotspotIndex >= 0 ? `${activeHotspotIndex + 1}/${hotspotCount}` : '0/0' }}
              </span>
              <Button
                variant="subtle"
                size="sm"
                class="flex-1 min-h-7 gap-1"
                :disabled="hotspotCount === 0"
                data-testid="btn-hotspot-next"
                @click="emit('nextHotspot')"
              >
                <span>下一处</span>
                <RiArrowRightSLine class="w-[14px] h-[14px]" aria-hidden="true" />
              </Button>
            </div>

            <Badge
              v-if="tilesSyncing"
              variant="warning"
              class="self-start"
              data-testid="compare-panel-tiles-syncing"
            >
              瓦片同步中...
            </Badge>
          </div>
        </TabsContent>

        <TabsContent value="overlay" class="p-2.5 flex flex-col gap-2.5">
          <div
            v-if="vramWarning"
            role="status"
            class="px-2 py-1.5 rounded-sm border border-status-warning bg-background text-meta text-status-warning"
            data-testid="compare-vram-warning"
          >
            {{ vramWarning }}
          </div>

          <div class="flex flex-col gap-1.5">
            <div class="flex items-center justify-between gap-2">
              <span class="text-meta text-text-secondary">
                叠图列表 ({{ overlaySheets.length }}/{{ MAX_OVERLAY_SHEETS }})
              </span>
              <Button
                variant="subtle"
                size="sm"
                class="px-1.5 min-w-0 min-h-6 gap-1"
                data-testid="btn-overlay-open-file"
                @click="emit('openCompareFile')"
              >
                <RiFolderOpenLine class="w-[13px] h-[13px] shrink-0" aria-hidden="true" />
                <span>打开图纸</span>
              </Button>
            </div>

            <div class="flex items-center gap-1.5">
              <Select
                v-model="selectedAddSceneKey"
                :options="overlayAddOptions"
                :disabled="overlayAddOptions.length === 0 || overlaySheets.length >= MAX_OVERLAY_SHEETS"
                class="flex-1 min-w-0"
                aria-label="选择要叠加的图纸"
                data-testid="overlay-add-select"
              />
              <Button
                variant="subtle"
                size="sm"
                class="px-2 min-w-0 min-h-[30px] gap-1 shrink-0"
                :disabled="!canAddOverlay"
                data-testid="btn-overlay-add"
                @click="handleAddOverlay"
              >
                <RiAddLine class="w-[14px] h-[14px]" aria-hidden="true" />
                <span>叠加</span>
              </Button>
            </div>
          </div>

          <div
            v-if="overlaySheets.length === 0"
            class="px-2 py-5 text-center text-body text-text-secondary"
            data-testid="overlay-empty-hint"
          >
            请至少添加 1 张图纸开始多图叠加
          </div>

          <div v-else class="flex flex-col gap-2">
            <div
              v-for="(sheet, idx) in overlaySheets"
              :key="sheet.sceneKey"
              class="flex flex-col gap-1.5 p-2 rounded-sm border border-border bg-background"
              :data-testid="`overlay-sheet-row-${idx}`"
            >
              <div class="flex items-center gap-1.5 min-w-0">
                <span
                  class="w-2.5 h-2.5 rounded-sm shrink-0"
                  :class="tintDotClass(sheet.tintIndex)"
                  aria-hidden="true"
                />
                <span
                  class="flex-1 min-w-0 truncate text-control text-foreground"
                  :title="sheet.label"
                >
                  {{ sheet.label }}
                </span>
                <Switch
                  :model-value="sheet.visible"
                  :aria-label="`显隐 ${sheet.label}`"
                  :data-testid="`overlay-sheet-visible-${idx}`"
                  @update:model-value="emit('setOverlayVisible', idx, $event)"
                />
                <IconButton
                  v-if="overlaySheets.length > 1"
                  :label="`移出叠图 ${sheet.label}`"
                  class="w-6 h-6"
                  :data-testid="`overlay-sheet-remove-${idx}`"
                  @click="emit('removeOverlaySheet', idx)"
                >
                  <RiDeleteBinLine class="w-[13px] h-[13px]" aria-hidden="true" />
                </IconButton>
              </div>

              <div class="flex items-center gap-2">
                <span class="text-meta text-text-secondary shrink-0">不透明度</span>
                <Slider
                  :model-value="Math.round(sheet.opacity * 100)"
                  :min="0"
                  :max="100"
                  :step="5"
                  :decimals="0"
                  class="flex-1 w-auto"
                  :aria-label="`${sheet.label} 不透明度`"
                  :data-testid="`overlay-sheet-opacity-${idx}`"
                  @update:model-value="emit('setOverlayOpacity', idx, $event / 100)"
                />
                <span class="min-w-[32px] text-right font-mono text-meta text-foreground tabular-nums">
                  {{ Math.round(sheet.opacity * 100) }}%
                </span>
              </div>

              <div class="flex items-center justify-between gap-1.5">
                <Button
                  variant="subtle"
                  size="sm"
                  class="px-2 min-w-0 min-h-6 gap-1"
                  :aria-pressed="sheet.tinted"
                  :data-testid="`overlay-sheet-tint-${idx}`"
                  @click="emit('toggleOverlayTint', idx)"
                >
                  <RiPaletteLine class="w-[13px] h-[13px] shrink-0" aria-hidden="true" />
                  <span>{{ sheet.tinted ? '染色' : '原色' }}</span>
                </Button>

                <Button
                  v-if="idx > 0"
                  variant="subtle"
                  size="sm"
                  class="px-2 min-w-0 min-h-6 gap-1"
                  :data-testid="`overlay-sheet-register-${idx}`"
                  @click="emit('startRegistration', sheet.sceneKey)"
                >
                  <RiCrosshair2Line class="w-[13px] h-[13px] shrink-0" aria-hidden="true" />
                  <span>配准</span>
                </Button>
                <Badge v-else>基准层</Badge>
              </div>
            </div>
          </div>
        </TabsContent>
      </ScrollArea>
    </Tabs>
  </FloatingPanel>
</template>
