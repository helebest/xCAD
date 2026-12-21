<script setup lang="ts">
import {
  RiCheckLine,
  RiDeleteBinLine,
  RiDownload2Line,
  RiEqualizerLine,
  RiFileCopyLine,
  RiFocus3Line,
  RiRulerLine,
} from '@remixicon/vue';
import type { EvaluatedMeasurement, MeasureDisplayUnit } from '@xcad/sdk';
import { computed, onUnmounted, ref } from 'vue';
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

const UNIT_OPTIONS: readonly MeasureDisplayUnit[] = ['mm', 'cm', 'm', 'in', 'ft'];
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
    items: readonly EvaluatedMeasurement[];
    selectedId: string | null;
    displayUnit?: MeasureDisplayUnit;
    precision?: number;
    calibrationFactor?: number;
    calibrationPresetLabel?: string | null;
    arcBottomBarOpen?: boolean;
  }>(),
  {
    displayUnit: 'mm',
    precision: 2,
    calibrationFactor: 1,
    calibrationPresetLabel: '1:1',
    arcBottomBarOpen: false,
  },
);

const emit = defineEmits<{
  close: [];
  focus: [item: EvaluatedMeasurement];
  copy: [item: EvaluatedMeasurement];
  remove: [id: string];
  clear: [];
  exportCsv: [];
  'update:displayUnit': [unit: MeasureDisplayUnit];
  'update:precision': [precision: number];
  openCalibration: [];
}>();

const copiedId = ref<string | null>(null);
let copiedTimer: ReturnType<typeof setTimeout> | null = null;

const activeMeasurement = computed<EvaluatedMeasurement | null>(() => {
  if (props.items.length === 0) return null;
  if (props.selectedId) {
    const match = props.items.find((item) => item.record.id === props.selectedId);
    if (match) return match;
  }
  return props.items[props.items.length - 1] ?? null;
});

const liveEquivalents = computed(() => computeMeasureUnitEquivalents(activeMeasurement.value));

const scaleBadgeText = computed<string>(() => {
  if (props.calibrationPresetLabel) {
    return props.calibrationPresetLabel;
  }
  const f = props.calibrationFactor;
  if (!Number.isFinite(f) || Math.abs(f - 1) < 1e-6) {
    return '1:1';
  }
  const rounded = Math.round(f);
  if (f >= 1 && Math.abs(f - rounded) < 1e-4) {
    return `1:${rounded}`;
  }
  return `×${f.toFixed(2)}`;
});

const panelClass = computed<string>(() => {
  const base =
    'max-w-[316px] w-[min(316px,calc(100vw-24px))] max-[640px]:max-w-[calc(100vw-88px)] max-[640px]:w-[min(316px,calc(100vw-88px))] max-h-[min(560px,calc(100vh-var(--xcad-topbar-offset,60px)-168px))] min-[860px]:max-[1280px]:max-h-[min(560px,calc(100vh-var(--xcad-topbar-offset,60px)-214px))] min-[860px]:max-[1280px]:[@media(pointer:coarse)]:max-h-[min(560px,calc(100vh-var(--xcad-topbar-offset,60px)-222px))] min-[640px]:max-[860px]:max-h-[calc(100vh-var(--xcad-topbar-offset,104px)-190px)] min-[640px]:max-[860px]:[@media(pointer:coarse)]:max-h-[calc(100vh-var(--xcad-topbar-offset,104px)-198px)]';
  const narrowMaxH = props.arcBottomBarOpen
    ? 'max-[640px]:max-h-[calc(100vh-var(--xcad-topbar-offset,148px)-164px)] max-[640px]:[@media(pointer:coarse)]:max-h-[calc(100vh-var(--xcad-topbar-offset,148px)-172px)]'
    : 'max-[640px]:max-h-[calc(100vh-var(--xcad-topbar-offset,104px)-64px)]';
  return `${base} ${narrowMaxH}`;
});

function handleUnitChange(ev: Event): void {
  const val = (ev.target as HTMLSelectElement).value;
  if (val === 'mm' || val === 'cm' || val === 'm' || val === 'in' || val === 'ft') {
    emit('update:displayUnit', val);
  }
}

function handlePrecisionChange(ev: Event): void {
  const val = Number((ev.target as HTMLSelectElement).value);
  if (Number.isInteger(val) && val >= 0 && val <= 6) {
    emit('update:precision', val);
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
    title="测量台账"
    title-id="measure-ledger-title"
    close-label="关闭测量台账"
    close-test-id="measure-ledger-close"
    placement="top-right"
    :class="panelClass"
    data-testid="measure-ledger-panel"
    @close="emit('close')"
  >
    <template #icon>
      <RiRulerLine class="w-[15px] h-[15px] text-focus-accent shrink-0" aria-hidden="true" />
    </template>

    <template #title-meta>
      <Badge mono data-testid="measure-ledger-count">
        {{ items.length }}
      </Badge>
    </template>

    <template #actions>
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
    </template>

    <!-- Compact Top Settings Strip: Unit / Precision / Current Scale Badge -->
    <div
      class="flex items-center gap-1.5 px-3 py-1.5 border-b border-border bg-surface-dim shrink-0"
      data-testid="measure-ledger-settings-strip"
    >
      <select
        :value="displayUnit"
        aria-label="测量显示单位"
        class="min-w-0 h-7 px-1.5 rounded-sm border border-border bg-surface text-foreground font-mono text-meta tabular-nums cursor-pointer focus:outline-none focus:border-focus-accent-border"
        data-testid="measure-unit-select"
        @change="handleUnitChange"
      >
        <option v-for="u in UNIT_OPTIONS" :key="u" :value="u">{{ u }}</option>
      </select>

      <select
        :value="precision"
        aria-label="测量小数精度"
        class="min-w-0 flex-1 h-7 px-1.5 rounded-sm border border-border bg-surface text-foreground font-mono text-meta tabular-nums cursor-pointer focus:outline-none focus:border-focus-accent-border"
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
        aria-label="比例校准与源单位设置"
        data-testid="btn-measure-calibration"
        @click="emit('openCalibration')"
      >
        <RiEqualizerLine class="w-[13px] h-[13px] shrink-0" aria-hidden="true" />
        <span class="font-mono text-meta tabular-nums" data-testid="measure-ledger-scale-badge">
          {{ scaleBadgeText }}
        </span>
      </Button>
    </div>

    <!-- Compact Live Multi-Unit Equivalent Strip (flat hairline, zero nested bordered cards) -->
    <div
      v-if="liveEquivalents.length > 0"
      class="grid grid-cols-2 gap-x-3 gap-y-0.5 px-3 py-1.5 border-b border-border bg-surface-dim text-meta shrink-0"
      data-testid="measure-unit-equivalents"
    >
      <div
        v-for="eq in liveEquivalents"
        :key="`${eq.label}-${eq.unit}`"
        class="flex items-center justify-between gap-1.5 min-w-0"
        :class="[
          eq.isCurrent ? 'text-focus-accent' : 'text-foreground',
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
        <span class="font-mono font-medium tabular-nums truncate" :title="eq.formatted">
          {{ eq.formatted }}
        </span>
      </div>
    </div>

    <div
      v-if="items.length === 0"
      class="px-3 py-6 text-center text-body text-text-secondary"
      data-testid="measure-ledger-empty"
    >
      暂无测量记录，请在画布拾取特征点或闭合区域
    </div>

    <ScrollArea v-else class="flex-1">
      <ul class="m-0 p-0 list-none divide-y divide-border" role="list">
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
              <span class="font-mono text-meta text-focus-accent tabular-nums shrink-0">
                M{{ index + 1 }}
              </span>
              <Badge>{{ MEASURE_TOOL_LABELS[item.record.kind] }}</Badge>
              <span class="text-meta text-text-secondary truncate">
                {{ formatMeasureSpaceBadge(item.record.space) }}
              </span>
            </div>

            <div class="flex items-center gap-0.5 shrink-0">
              <IconButton
                label="定位测量"
                variant="subtle"
                class="min-w-[24px] min-h-[24px]"
                :data-testid="`btn-measure-focus-${item.record.id}`"
                @click.stop="emit('focus', item)"
              >
                <RiFocus3Line class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
              </IconButton>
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
    </ScrollArea>
  </FloatingPanel>
</template>
