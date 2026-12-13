<script setup lang="ts">
import {
  RiArrowDownSLine,
  RiArrowUpSLine,
  RiCheckLine,
  RiCompass3Line,
  RiDeleteBinLine,
  RiDownload2Line,
  RiDraftLine,
  RiEqualizerLine,
  RiFileCopyLine,
  RiMapPinLine,
  RiRouteLine,
  RiRulerLine,
  RiShapeLine,
} from '@remixicon/vue';
import type { EvaluatedMeasurement, MeasureDisplayUnit, MeasureToolKind } from '@xcad/sdk';
import { computed, onUnmounted, ref, watch, type Component } from 'vue';
import { computeMeasureUnitEquivalents } from '../lib/measure-equivalents';
import {
  MEASURE_TOOL_LABELS,
  formatEvaluatedPrimary,
  formatEvaluatedSecondary,
  formatMeasureSpaceBadge,
} from '../measure-overlay';
import { Badge } from './ui/badge';
import { Button, IconButton } from './ui/button';
import { FloatingPanel } from './ui/floating-panel';
import { ScrollArea } from './ui/scroll-area';
import { ToggleGroup, ToggleGroupItem } from './ui/toggle-group';

interface ModeOption {
  id: MeasureToolKind;
  label: string;
  icon: Component;
}

const MODE_OPTIONS: readonly ModeOption[] = [
  { id: 'length', label: '长度', icon: RiRulerLine },
  { id: 'polyline', label: '连续', icon: RiRouteLine },
  { id: 'area', label: '面积', icon: RiShapeLine },
  { id: 'angle', label: '角度', icon: RiCompass3Line },
  { id: 'coordinate', label: '坐标', icon: RiMapPinLine },
  { id: 'arc', label: '弧长', icon: RiDraftLine },
];

const UNIT_OPTIONS: readonly MeasureDisplayUnit[] = ['mm', 'cm', 'm', 'in', 'ft'];
const SCALE_PRESET_OPTIONS = ['1:1', '1:50', '1:100', '1:200'] as const;
const PRECISION_OPTIONS = [
  { value: 0, label: '0' },
  { value: 1, label: '0.0' },
  { value: 2, label: '0.00' },
  { value: 3, label: '0.000' },
  { value: 4, label: '0.0000' },
  { value: 5, label: '0.00000' },
  { value: 6, label: '0.000000' },
] as const;

const props = withDefaults(
  defineProps<{
    open: boolean;
    activeMode: MeasureToolKind;
    areaMode: 'ring' | 'polygon';
    angleMode: 'two-line' | 'three-point';
    displayUnit: MeasureDisplayUnit;
    calibrationFactor: number;
    calibrationPresetLabel?: string | null;
    precision?: number;
    items: readonly EvaluatedMeasurement[];
    selectedId: string | null;
    hintText?: string | null;
    preserveCollapsedOnOpen?: boolean;
  }>(),
  {
    calibrationPresetLabel: '1:1',
    precision: 2,
    hintText: null,
    preserveCollapsedOnOpen: false,
  },
);

const emit = defineEmits<{
  close: [];
  'update:activeMode': [mode: MeasureToolKind];
  'update:areaMode': [mode: 'ring' | 'polygon'];
  'update:angleMode': [mode: 'two-line' | 'three-point'];
  'update:displayUnit': [unit: MeasureDisplayUnit];
  'update:precision': [precision: number];
  applyScalePreset: [presetLabel: string];
  openCalibration: [];
  focus: [item: EvaluatedMeasurement];
  copy: [item: EvaluatedMeasurement];
  remove: [id: string];
  clear: [];
  exportCsv: [];
}>();

const copiedId = ref<string | null>(null);
const collapsed = ref(false);
let copiedTimer: ReturnType<typeof setTimeout> | null = null;

watch(
  () => props.open,
  (isOpen) => {
    if (isOpen && !props.preserveCollapsedOnOpen) {
      collapsed.value = false;
    }
  },
);

const activeMeasurement = computed<EvaluatedMeasurement | null>(() => {
  if (props.items.length === 0) return null;
  if (props.selectedId) {
    const match = props.items.find((item) => item.record.id === props.selectedId);
    if (match) return match;
  }
  return props.items[props.items.length - 1] ?? null;
});

const liveEquivalents = computed(() => computeMeasureUnitEquivalents(activeMeasurement.value));

const calibrationBadgeText = computed(() => {
  if (Math.abs(props.calibrationFactor - 1) < 1e-6) {
    return '校准';
  }
  return `×${props.calibrationFactor.toFixed(2)}`;
});

const selectedScaleValue = computed(() => {
  const label = props.calibrationPresetLabel ?? '';
  if ((SCALE_PRESET_OPTIONS as readonly string[]).includes(label)) {
    return label;
  }
  return 'custom';
});

function handleUnitChange(ev: Event): void {
  const val = (ev.target as HTMLSelectElement).value;
  if (val === 'mm' || val === 'cm' || val === 'm' || val === 'in' || val === 'ft') {
    emit('update:displayUnit', val);
  }
}

function handleScalePresetChange(ev: Event): void {
  const val = (ev.target as HTMLSelectElement).value;
  if ((SCALE_PRESET_OPTIONS as readonly string[]).includes(val)) {
    emit('applyScalePreset', val);
  }
}

function handlePrecisionChange(ev: Event): void {
  const val = Number((ev.target as HTMLSelectElement).value);
  if (Number.isInteger(val) && val >= 0 && val <= 6) {
    emit('update:precision', val);
  }
}

function handleAreaModeChange(val: string): void {
  if (val === 'ring' || val === 'polygon') {
    emit('update:areaMode', val);
  }
}

function handleAngleModeChange(val: string): void {
  if (val === 'two-line' || val === 'three-point') {
    emit('update:angleMode', val);
  }
}

async function handleCopy(item: EvaluatedMeasurement): Promise<void> {
  emit('copy', item);
  if (typeof navigator === 'undefined' || !navigator.clipboard?.writeText) {
    return;
  }
  try {
    await navigator.clipboard.writeText(formatEvaluatedPrimary(item));
    copiedId.value = item.record.id;
    if (copiedTimer) clearTimeout(copiedTimer);
    copiedTimer = setTimeout(() => {
      copiedId.value = null;
      copiedTimer = null;
    }, 1200);
  } catch {
    copiedId.value = null;
  }
}

onUnmounted(() => {
  if (copiedTimer) {
    clearTimeout(copiedTimer);
    copiedTimer = null;
  }
});
</script>

<template>
  <FloatingPanel
    :open="open"
    title="测量模式"
    title-id="measure-mode-panel-title"
    close-label="退出测量模式"
    close-test-id="btn-measure-exit"
    placement="top-right"
    class="max-w-[336px] w-[min(336px,calc(100vw-24px))] max-[640px]:max-w-[calc(100vw-88px)] max-[640px]:w-[min(336px,calc(100vw-88px))] max-h-[min(560px,calc(100vh-var(--xcad-topbar-offset,60px)-168px))] min-[860px]:max-[1280px]:max-h-[min(560px,calc(100vh-var(--xcad-topbar-offset,60px)-214px))] min-[860px]:max-[1280px]:[@media(pointer:coarse)]:max-h-[min(560px,calc(100vh-var(--xcad-topbar-offset,60px)-222px))] min-[640px]:max-[860px]:max-h-[calc(100vh-var(--xcad-topbar-offset,104px)-190px)] min-[640px]:max-[860px]:[@media(pointer:coarse)]:max-h-[calc(100vh-var(--xcad-topbar-offset,104px)-198px)] max-[640px]:max-h-[calc(100vh-var(--xcad-topbar-offset,104px)-64px)]"
    data-testid="measure-mode-panel"
    @close="emit('close')"
  >
    <template #icon>
      <RiRulerLine class="w-[15px] h-[15px] text-focus-accent shrink-0" aria-hidden="true" />
    </template>

    <template #title-meta>
      <Badge mono data-testid="measure-ledger-count">{{ items.length }}</Badge>
    </template>

    <template #actions>
      <IconButton
        :label="collapsed ? '展开测量面板' : '折叠测量面板'"
        :aria-expanded="!collapsed"
        data-testid="btn-measure-collapse"
        @click="collapsed = !collapsed"
      >
        <RiArrowDownSLine v-if="collapsed" class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
        <RiArrowUpSLine v-else class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
      </IconButton>
    </template>

    <ScrollArea v-show="!collapsed" class="flex-1 flex flex-col">
    <!-- Tool selector grid (6 measurement modes) -->
    <div class="flex flex-col gap-2 px-3 py-2.5 border-b border-border shrink-0" data-testid="measure-sub-toolbar">
      <div class="grid grid-cols-3 gap-1" role="group" aria-label="测量工具选择">
        <Button
          v-for="mode in MODE_OPTIONS"
          :key="mode.id"
          variant="ghost"
          active-tone="focus"
          size="sm"
          :pressed="activeMode === mode.id"
          class="min-h-7 px-1.5 py-0.5 gap-1 justify-center whitespace-nowrap"
          :data-testid="`measure-mode-${mode.id}`"
          @click="emit('update:activeMode', mode.id)"
        >
          <component :is="mode.icon" class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
          <span>{{ mode.label }}</span>
        </Button>
      </div>

      <!-- Contextual sub-mode toggle (Area / Angle) -->
      <div v-if="activeMode === 'area'" class="flex items-center justify-between gap-2">
        <span class="text-meta text-text-secondary">面积拾取</span>
        <ToggleGroup
          :model-value="areaMode"
          label="面积拾取模式"
          @update:model-value="handleAreaModeChange"
        >
          <ToggleGroupItem value="ring" class="whitespace-nowrap" data-testid="measure-area-mode-ring">
            闭合区
          </ToggleGroupItem>
          <ToggleGroupItem value="polygon" class="whitespace-nowrap" data-testid="measure-area-mode-polygon">
            多边形
          </ToggleGroupItem>
        </ToggleGroup>
      </div>

      <div v-else-if="activeMode === 'angle'" class="flex items-center justify-between gap-2">
        <span class="text-meta text-text-secondary">角度拾取</span>
        <ToggleGroup
          :model-value="angleMode"
          label="角度拾取模式"
          @update:model-value="handleAngleModeChange"
        >
          <ToggleGroupItem value="two-line" class="whitespace-nowrap" data-testid="measure-angle-mode-two-line">
            两线
          </ToggleGroupItem>
          <ToggleGroupItem value="three-point" class="whitespace-nowrap" data-testid="measure-angle-mode-three-point">
            三点
          </ToggleGroupItem>
        </ToggleGroup>
      </div>

      <!-- Unit / Scale / Precision controls -->
      <div class="grid grid-cols-[minmax(0,1fr)_minmax(0,1fr)_minmax(0,1fr)_auto] max-[420px]:grid-cols-2 gap-1 items-center">
        <select
          :value="displayUnit"
          aria-label="测量显示单位"
          class="min-w-0 w-full h-7 px-1.5 rounded-sm border border-border bg-surface text-foreground font-mono text-meta tabular-nums cursor-pointer"
          data-testid="measure-unit-select"
          @change="handleUnitChange"
        >
          <option v-for="u in UNIT_OPTIONS" :key="u" :value="u">{{ u }}</option>
        </select>

        <select
          :value="selectedScaleValue"
          aria-label="图纸测量比例"
          class="min-w-0 w-full h-7 px-1.5 rounded-sm border border-border bg-surface text-foreground font-mono text-meta tabular-nums cursor-pointer"
          data-testid="measure-scale-preset-select"
          @change="handleScalePresetChange"
        >
          <option v-for="preset in SCALE_PRESET_OPTIONS" :key="preset" :value="preset">
            {{ preset }}
          </option>
          <option v-if="selectedScaleValue === 'custom'" value="custom" disabled>
            自定义
          </option>
        </select>

        <select
          :value="precision"
          aria-label="测量小数精度"
          class="min-w-0 w-full h-7 px-1.5 rounded-sm border border-border bg-surface text-foreground font-mono text-meta tabular-nums cursor-pointer"
          data-testid="measure-precision-select"
          @change="handlePrecisionChange"
        >
          <option v-for="opt in PRECISION_OPTIONS" :key="opt.value" :value="opt.value">
            {{ opt.label }}
          </option>
        </select>

        <Button
          variant="outline"
          size="sm"
          class="min-h-7 px-1.5 gap-1 whitespace-nowrap shrink-0"
          aria-label="比例校准与精度设置"
          data-testid="btn-measure-calibration"
          @click="emit('openCalibration')"
        >
          <RiEqualizerLine class="w-[13px] h-[13px] shrink-0" aria-hidden="true" />
          <span class="font-mono text-meta tabular-nums">{{ calibrationBadgeText }}</span>
        </Button>
      </div>

      <div
        v-if="hintText"
        class="px-2 py-1 rounded-sm bg-surface-dim border border-border-subtle text-meta text-text-secondary"
        data-testid="measure-hint-pill"
      >
        {{ hintText }}
      </div>
    </div>

    <!-- Real-time Multi-Unit Equivalent Conversion Card -->
    <div
      class="flex flex-col gap-1.5 px-3 py-2.5 border-b border-border bg-surface-dim shrink-0"
      data-testid="measure-unit-equivalents"
    >
      <div class="flex items-center justify-between gap-2">
        <span class="text-meta font-medium text-text-secondary">实时多单位等效换算</span>
        <span v-if="activeMeasurement" class="font-mono text-meta text-focus-accent tabular-nums">
          {{ formatEvaluatedPrimary(activeMeasurement) }}
        </span>
      </div>

      <div v-if="liveEquivalents.length > 0" class="grid grid-cols-2 gap-1.5">
        <div
          v-for="eq in liveEquivalents"
          :key="`${eq.label}-${eq.unit}`"
          class="flex items-center justify-between gap-1.5 px-2 py-1 rounded-sm border text-meta"
          :class="[
            eq.isCurrent
              ? 'bg-focus-accent-surface border-focus-accent-border text-focus-accent'
              : 'bg-surface border-border-subtle text-foreground',
            activeMeasurement?.record.kind === 'coordinate' && 'col-span-2',
          ]"
        >
          <span class="text-text-secondary shrink-0">
            {{
              activeMeasurement &&
              (activeMeasurement.record.kind === 'coordinate' ||
                activeMeasurement.record.kind === 'angle')
                ? `${eq.label} (${eq.unit})`
                : eq.unit
            }}
          </span>
          <span
            class="font-mono font-medium tabular-nums truncate"
            :title="eq.formatted"
          >
            {{ eq.formatted }}
          </span>
        </div>
      </div>
      <div v-else class="text-meta text-text-muted">
        在画布完成一次测量后自动换算 mm / cm / m / in 等效读数
      </div>
    </div>

    <!-- Integrated Measurement Ledger -->
    <div class="flex flex-col flex-1 min-h-[140px]" data-testid="measure-ledger-panel">
      <div class="flex items-center justify-between gap-2 px-3 py-1.5 border-b border-border-subtle shrink-0">
        <span class="text-meta font-medium text-text-secondary">测量记录清单</span>
        <div class="flex items-center gap-1">
          <Button
            variant="subtle"
            size="sm"
            class="px-1.5 min-w-0 min-h-6 gap-1"
            :disabled="items.length === 0"
            aria-label="导出测量台账 CSV"
            data-testid="btn-measure-export-csv"
            @click="emit('exportCsv')"
          >
            <RiDownload2Line class="w-[13px] h-[13px] shrink-0" aria-hidden="true" />
            <span>CSV</span>
          </Button>
          <Button
            variant="subtle"
            size="sm"
            class="px-1.5 min-w-0 min-h-6"
            :disabled="items.length === 0"
            data-testid="btn-measure-clear-all"
            @click="emit('clear')"
          >
            清空
          </Button>
        </div>
      </div>

      <div
        v-if="items.length === 0"
        class="px-3 py-5 text-center text-meta text-text-secondary"
        data-testid="measure-ledger-empty"
      >
        暂无测量记录，请在画布拾取特征点或闭合区域
      </div>

      <div v-else class="flex-1">
        <ul class="m-0 p-0 list-none divide-y divide-border-subtle" role="list">
          <li
            v-for="(item, index) in items"
            :key="item.record.id"
            class="flex flex-col gap-1 px-3 py-2 cursor-pointer transition-colors duration-150 ease-out hover:bg-surface-hover"
            :class="item.record.id === selectedId ? 'bg-surface-hover' : ''"
            :data-testid="`measure-ledger-item-${item.record.id}`"
            @click="emit('focus', item)"
          >
            <div class="flex items-center justify-between gap-1.5">
              <div class="flex items-center gap-1.5 min-w-0">
                <span class="font-mono text-meta text-text-secondary tabular-nums shrink-0">
                  {{ index + 1 }}.
                </span>
                <Badge>{{ MEASURE_TOOL_LABELS[item.record.kind] }}</Badge>
                <span class="text-meta text-text-secondary truncate">
                  {{ formatMeasureSpaceBadge(item.record.space) }}
                </span>
              </div>

              <div class="flex items-center gap-0.5 shrink-0">
                <IconButton
                  :label="copiedId === item.record.id ? '已复制读数' : '复制测量读数'"
                  variant="subtle"
                  class="min-w-[24px] min-h-[24px]"
                  :data-testid="`btn-measure-copy-${item.record.id}`"
                  @click.stop="handleCopy(item)"
                >
                  <RiCheckLine
                    v-if="copiedId === item.record.id"
                    class="w-[14px] h-[14px] text-status-success shrink-0"
                    aria-hidden="true"
                  />
                  <RiFileCopyLine
                    v-else
                    class="w-[14px] h-[14px] shrink-0"
                    aria-hidden="true"
                  />
                </IconButton>
                <IconButton
                  label="删除该条测量记录"
                  variant="subtle"
                  class="min-w-[24px] min-h-[24px]"
                  :data-testid="`btn-measure-delete-${item.record.id}`"
                  @click.stop="emit('remove', item.record.id)"
                >
                  <RiDeleteBinLine class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
                </IconButton>
              </div>
            </div>

            <div class="font-mono text-body font-medium text-foreground tabular-nums break-all">
              {{ formatEvaluatedPrimary(item) }}
            </div>

            <div
              v-if="formatEvaluatedSecondary(item)"
              class="font-mono text-meta text-text-secondary tabular-nums break-all"
            >
              {{ formatEvaluatedSecondary(item) }}
            </div>

            <div
              v-if="
                item.isTilted3dProjection ||
                (item.record.kind === 'area' && item.record.isSelfIntersecting)
              "
              class="flex flex-wrap items-center gap-1 pt-0.5"
            >
              <span
                v-if="item.isTilted3dProjection"
                class="px-1 py-0 rounded-sm bg-background border border-border text-meta text-status-warning"
                data-testid="measure-warning-tilted-3d"
              >
                三维斜视口（投影尺寸）
              </span>
              <span
                v-if="item.record.kind === 'area' && item.record.isSelfIntersecting"
                class="px-1 py-0 rounded-sm bg-background border border-border text-meta text-status-warning"
                data-testid="measure-warning-self-intersecting"
              >
                自交净面积
              </span>
            </div>
          </li>
        </ul>
      </div>
    </div>
    </ScrollArea>
  </FloatingPanel>
</template>
