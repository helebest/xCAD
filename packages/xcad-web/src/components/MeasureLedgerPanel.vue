<script setup lang="ts">
import {
  RiArrowDownSLine,
  RiArrowUpSLine,
  RiCheckLine,
  RiDeleteBinLine,
  RiFileCopyLine,
  RiFocus3Line,
  RiRulerLine,
} from '@remixicon/vue';
import type { EvaluatedMeasurement, MeasureDisplayUnit } from '@xcad/sdk';
import { computed, nextTick, onUnmounted, ref, watch } from 'vue';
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
import { Popover } from './ui/popover';
import { ScrollArea } from './ui/scroll-area';

const UNIT_OPTIONS: readonly { value: MeasureDisplayUnit; label: string }[] = [
  { value: 'mm', label: '毫米 (mm)' },
  { value: 'cm', label: '厘米 (cm)' },
  { value: 'm', label: '米 (m)' },
  { value: 'in', label: '英寸 (in)' },
  { value: 'ft', label: '英尺 (ft)' },
];

const PRECISION_OPTIONS: readonly { value: number; label: string }[] = [
  { value: 0, label: '0 位 (0)' },
  { value: 1, label: '1 位 (0.0)' },
  { value: 2, label: '2 位 (0.00)' },
  { value: 3, label: '3 位 (0.000)' },
  { value: 4, label: '4 位 (0.0000)' },
  { value: 5, label: '5 位 (0.00000)' },
  { value: 6, label: '6 位 (0.000000)' },
];

const props = withDefaults(
  defineProps<{
    open: boolean;
    items: readonly EvaluatedMeasurement[];
    selectedId: string | null;
    displayUnit?: MeasureDisplayUnit;
    precision?: number;
    calibrationFactor?: number;
    calibrationPresetLabel?: string | null;
    hasSourceUnitOverride?: boolean;
    arcBottomBarOpen?: boolean;
  }>(),
  {
    displayUnit: 'mm',
    precision: 2,
    calibrationFactor: 1,
    calibrationPresetLabel: '1:1',
    hasSourceUnitOverride: false,
    arcBottomBarOpen: false,
  },
);

const emit = defineEmits<{
  close: [];
  focus: [item: EvaluatedMeasurement];
  copy: [item: EvaluatedMeasurement];
  remove: [id: string];
  clear: [];
  'update:displayUnit': [unit: MeasureDisplayUnit];
  'update:precision': [precision: number];
  openCalibration: [];
}>();

const copiedId = ref<string | null>(null);
let copiedTimer: ReturnType<typeof setTimeout> | null = null;

const unitOpen = ref(false);
const precisionOpen = ref(false);
const unitTriggerRef = ref<HTMLButtonElement | null>(null);
const unitListboxRef = ref<HTMLUListElement | null>(null);
const precisionTriggerRef = ref<HTMLButtonElement | null>(null);
const precisionListboxRef = ref<HTMLUListElement | null>(null);
const activeUnitIdx = ref(0);
const activePrecisionIdx = ref(2);

const isCalibrationActive = computed<boolean>(
  () =>
    props.hasSourceUnitOverride ||
    (Number.isFinite(props.calibrationFactor) && Math.abs(props.calibrationFactor - 1) >= 1e-6),
);

function focusOptionAt(listbox: HTMLUListElement | null, index: number): void {
  if (!listbox) return;
  const opts = Array.from(listbox.querySelectorAll<HTMLElement>('[role="option"]'));
  opts[index]?.focus({ preventScroll: true });
}

watch(
  () => props.open,
  (isOpen) => {
    if (!isOpen) {
      unitOpen.value = false;
      precisionOpen.value = false;
    }
  },
);

watch(
  [unitOpen, unitListboxRef],
  ([isOpen, listboxEl], [prevOpen]) => {
    if (!isOpen) return;
    if (!prevOpen) {
      precisionOpen.value = false;
      const idx = UNIT_OPTIONS.findIndex((o) => o.value === props.displayUnit);
      activeUnitIdx.value = idx >= 0 ? idx : 0;
    }
    if (listboxEl) {
      focusOptionAt(listboxEl, activeUnitIdx.value);
    }
  },
  { flush: 'post' },
);

watch(
  [precisionOpen, precisionListboxRef],
  ([isOpen, listboxEl], [prevOpen]) => {
    if (!isOpen) return;
    if (!prevOpen) {
      unitOpen.value = false;
      const idx = PRECISION_OPTIONS.findIndex((o) => o.value === props.precision);
      activePrecisionIdx.value = idx >= 0 ? idx : 0;
    }
    if (listboxEl) {
      focusOptionAt(listboxEl, activePrecisionIdx.value);
    }
  },
  { flush: 'post' },
);

function selectUnit(next: MeasureDisplayUnit): void {
  emit('update:displayUnit', next);
  unitOpen.value = false;
  void nextTick(() => {
    unitTriggerRef.value?.focus({ preventScroll: true });
  });
}

function selectPrecision(next: number): void {
  emit('update:precision', next);
  precisionOpen.value = false;
  void nextTick(() => {
    precisionTriggerRef.value?.focus({ preventScroll: true });
  });
}

function handleUnitEscapeClose(): void {
  void nextTick(() => {
    unitTriggerRef.value?.focus({ preventScroll: true });
  });
}

function handlePrecisionEscapeClose(): void {
  void nextTick(() => {
    precisionTriggerRef.value?.focus({ preventScroll: true });
  });
}

function handleUnitTriggerKeyDown(ev: KeyboardEvent): void {
  if (ev.altKey || ev.ctrlKey || ev.metaKey || ev.defaultPrevented) return;
  if (ev.key === 'ArrowDown' || ev.key === 'ArrowUp') {
    ev.preventDefault();
    if (unitOpen.value && unitListboxRef.value) {
      handleUnitListboxKeyDown(ev);
      return;
    }
    unitOpen.value = true;
  }
}

function handlePrecisionTriggerKeyDown(ev: KeyboardEvent): void {
  if (ev.altKey || ev.ctrlKey || ev.metaKey || ev.defaultPrevented) return;
  if (ev.key === 'ArrowDown' || ev.key === 'ArrowUp') {
    ev.preventDefault();
    if (precisionOpen.value && precisionListboxRef.value) {
      handlePrecisionListboxKeyDown(ev);
      return;
    }
    precisionOpen.value = true;
  }
}

function handleUnitListboxKeyDown(ev: KeyboardEvent): void {
  if (ev.altKey || ev.ctrlKey || ev.metaKey) return;
  const total = UNIT_OPTIONS.length;
  if (ev.key === 'Escape') {
    ev.preventDefault();
    ev.stopPropagation();
    unitOpen.value = false;
    handleUnitEscapeClose();
    return;
  }
  let nextIdx: number | null = null;
  if (ev.key === 'ArrowDown') nextIdx = (activeUnitIdx.value + 1) % total;
  else if (ev.key === 'ArrowUp') nextIdx = (activeUnitIdx.value - 1 + total) % total;
  else if (ev.key === 'Home') nextIdx = 0;
  else if (ev.key === 'End') nextIdx = total - 1;
  else if (ev.key === 'Enter' || ev.key === ' ') {
    ev.preventDefault();
    const chosen = UNIT_OPTIONS[activeUnitIdx.value];
    if (chosen) selectUnit(chosen.value);
    return;
  }
  if (nextIdx !== null) {
    ev.preventDefault();
    activeUnitIdx.value = nextIdx;
    focusOptionAt(unitListboxRef.value, nextIdx);
  }
}

function handlePrecisionListboxKeyDown(ev: KeyboardEvent): void {
  if (ev.altKey || ev.ctrlKey || ev.metaKey) return;
  const total = PRECISION_OPTIONS.length;
  if (ev.key === 'Escape') {
    ev.preventDefault();
    ev.stopPropagation();
    precisionOpen.value = false;
    handlePrecisionEscapeClose();
    return;
  }
  let nextIdx: number | null = null;
  if (ev.key === 'ArrowDown') nextIdx = (activePrecisionIdx.value + 1) % total;
  else if (ev.key === 'ArrowUp') nextIdx = (activePrecisionIdx.value - 1 + total) % total;
  else if (ev.key === 'Home') nextIdx = 0;
  else if (ev.key === 'End') nextIdx = total - 1;
  else if (ev.key === 'Enter' || ev.key === ' ') {
    ev.preventDefault();
    const chosen = PRECISION_OPTIONS[activePrecisionIdx.value];
    if (chosen) selectPrecision(chosen.value);
    return;
  }
  if (nextIdx !== null) {
    ev.preventDefault();
    activePrecisionIdx.value = nextIdx;
    focusOptionAt(precisionListboxRef.value, nextIdx);
  }
}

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
      <span
        class="font-sans text-control leading-none text-text-secondary tabular-nums"
        data-testid="measure-ledger-count"
      >{{ items.length }}</span>
    </template>

    <template #actions>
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

    <!-- Compact 3-Column Themed Control Strip: Unit / Precision / Calibration Scale -->
    <div
      class="grid grid-cols-3 gap-1.5 px-3 py-1.5 border-b border-border bg-surface-dim shrink-0"
      data-testid="measure-ledger-settings-strip"
    >
      <Popover
        v-model:open="unitOpen"
        side="bottom"
        align="start"
        :side-offset="4"
        portal-to="body"
        :prevent-open-auto-focus="true"
        content-class="z-[45] min-w-[132px] p-1 rounded-md border border-border bg-surface-elevated shadow-window"
        @escape-close="handleUnitEscapeClose"
      >
        <template #trigger>
          <button
            ref="unitTriggerRef"
            type="button"
            aria-haspopup="listbox"
            :aria-expanded="unitOpen ? 'true' : 'false'"
            aria-controls="measure-unit-listbox"
            :aria-label="`测量显示单位 ${displayUnit}`"
            class="min-w-0 w-full h-7 px-1.5 inline-flex items-center justify-between gap-1 rounded-sm border font-sans text-control leading-none tabular-nums cursor-pointer transition-colors duration-150 ease-out focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-focus-accent-border"
            :class="
              unitOpen
                ? 'border-focus-accent-border bg-surface text-foreground'
                : 'border-border bg-surface text-foreground hover:border-outline hover:bg-surface-container'
            "
            data-testid="measure-unit-select"
            @keydown="handleUnitTriggerKeyDown"
          >
            <span class="inline-flex items-center gap-1 min-w-0">
              <span class="text-meta text-text-secondary shrink-0">单位</span>
              <span class="font-medium truncate">{{ displayUnit }}</span>
            </span>
            <RiArrowUpSLine
              v-if="unitOpen"
              class="w-3.5 h-3.5 text-text-secondary shrink-0"
              aria-hidden="true"
            />
            <RiArrowDownSLine
              v-else
              class="w-3.5 h-3.5 text-text-secondary shrink-0"
              aria-hidden="true"
            />
          </button>
        </template>

        <ul
          id="measure-unit-listbox"
          ref="unitListboxRef"
          role="listbox"
          aria-label="测量显示单位选项"
          data-testid="measure-unit-listbox"
          class="m-0 p-0 list-none flex flex-col gap-0.5"
          @keydown="handleUnitListboxKeyDown"
        >
          <li
            v-for="(opt, idx) in UNIT_OPTIONS"
            :key="opt.value"
            role="option"
            :aria-selected="displayUnit === opt.value ? 'true' : 'false'"
            :tabindex="activeUnitIdx === idx ? 0 : -1"
            :data-testid="`measure-unit-option-${opt.value}`"
            class="flex cursor-pointer items-center justify-between gap-2 rounded-sm px-2 py-1.5 font-sans text-control tabular-nums transition-colors duration-150 ease-out focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-focus-accent-border"
            :class="
              displayUnit === opt.value
                ? 'bg-focus-accent-surface text-focus-accent font-medium'
                : 'text-foreground hover:bg-surface-hover'
            "
            @click="selectUnit(opt.value)"
          >
            <span>{{ opt.label }}</span>
            <RiCheckLine
              v-if="displayUnit === opt.value"
              class="w-3.5 h-3.5 text-focus-accent shrink-0"
              aria-hidden="true"
            />
          </li>
        </ul>
      </Popover>

      <Popover
        v-model:open="precisionOpen"
        side="bottom"
        align="center"
        :side-offset="4"
        portal-to="body"
        :prevent-open-auto-focus="true"
        content-class="z-[45] min-w-[144px] p-1 rounded-md border border-border bg-surface-elevated shadow-window"
        @escape-close="handlePrecisionEscapeClose"
      >
        <template #trigger>
          <button
            ref="precisionTriggerRef"
            type="button"
            aria-haspopup="listbox"
            :aria-expanded="precisionOpen ? 'true' : 'false'"
            aria-controls="measure-precision-listbox"
            :aria-label="`测量小数精度 ${precision}位`"
            class="min-w-0 w-full h-7 px-1.5 inline-flex items-center justify-between gap-1 rounded-sm border font-sans text-control leading-none tabular-nums cursor-pointer transition-colors duration-150 ease-out focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-focus-accent-border"
            :class="
              precisionOpen
                ? 'border-focus-accent-border bg-surface text-foreground'
                : 'border-border bg-surface text-foreground hover:border-outline hover:bg-surface-container'
            "
            data-testid="measure-precision-select"
            @keydown="handlePrecisionTriggerKeyDown"
          >
            <span class="inline-flex items-center gap-1 min-w-0">
              <span class="text-meta text-text-secondary shrink-0">精度</span>
              <span class="font-medium truncate">{{ precision }}位</span>
            </span>
            <RiArrowUpSLine
              v-if="precisionOpen"
              class="w-3.5 h-3.5 text-text-secondary shrink-0"
              aria-hidden="true"
            />
            <RiArrowDownSLine
              v-else
              class="w-3.5 h-3.5 text-text-secondary shrink-0"
              aria-hidden="true"
            />
          </button>
        </template>

        <ul
          id="measure-precision-listbox"
          ref="precisionListboxRef"
          role="listbox"
          aria-label="测量小数精度选项"
          data-testid="measure-precision-listbox"
          class="m-0 p-0 list-none flex flex-col gap-0.5"
          @keydown="handlePrecisionListboxKeyDown"
        >
          <li
            v-for="(opt, idx) in PRECISION_OPTIONS"
            :key="opt.value"
            role="option"
            :aria-selected="precision === opt.value ? 'true' : 'false'"
            :tabindex="activePrecisionIdx === idx ? 0 : -1"
            :data-testid="`measure-precision-option-${opt.value}`"
            class="flex cursor-pointer items-center justify-between gap-2 rounded-sm px-2 py-1.5 font-sans text-control tabular-nums transition-colors duration-150 ease-out focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-focus-accent-border"
            :class="
              precision === opt.value
                ? 'bg-focus-accent-surface text-focus-accent font-medium'
                : 'text-foreground hover:bg-surface-hover'
            "
            @click="selectPrecision(opt.value)"
          >
            <span>{{ opt.label }}</span>
            <RiCheckLine
              v-if="precision === opt.value"
              class="w-3.5 h-3.5 text-focus-accent shrink-0"
              aria-hidden="true"
            />
          </li>
        </ul>
      </Popover>

      <button
        type="button"
        :aria-label="`比例校准与源单位设置 ${scaleBadgeText}`"
        data-testid="btn-measure-calibration"
        class="min-w-0 w-full h-7 px-1.5 inline-flex items-center justify-between gap-1 rounded-sm border font-sans text-control leading-none tabular-nums cursor-pointer transition-colors duration-150 ease-out focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-focus-accent-border"
        :class="
          isCalibrationActive
            ? 'border-focus-accent-border bg-focus-accent-surface text-focus-accent font-medium'
            : 'border-border bg-surface text-foreground hover:border-outline hover:bg-surface-container'
        "
        @click="emit('openCalibration')"
      >
        <span
          class="text-meta shrink-0"
          :class="isCalibrationActive ? 'text-focus-accent' : 'text-text-secondary'"
        >
          比例
        </span>
        <span
          class="font-sans text-control leading-none tabular-nums truncate"
          :class="isCalibrationActive ? 'text-focus-accent font-medium' : 'font-medium text-foreground'"
          data-testid="measure-ledger-scale-badge"
        >
          {{ scaleBadgeText }}
        </span>
      </button>
    </div>

    <!-- Compact Live Multi-Unit Equivalent Strip (flat hairline, zero nested bordered cards) -->
    <div
      v-if="liveEquivalents.length > 0"
      class="grid grid-cols-2 gap-x-3 gap-y-1 px-3 py-1.5 border-b border-border bg-surface-dim shrink-0"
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
        <span class="font-sans text-meta leading-none text-text-secondary shrink-0">
          {{
            activeMeasurement &&
            (activeMeasurement.record.kind === 'coordinate' ||
              activeMeasurement.record.kind === 'angle')
              ? `${eq.label} (${eq.unit})`
              : eq.unit
          }}
        </span>
        <span
          class="font-sans text-meta font-medium leading-none tabular-nums truncate"
          :title="eq.formatted"
        >
          {{ eq.formatted }}
        </span>
      </div>
    </div>

    <div
      v-if="items.length === 0"
      class="px-3 py-6 text-center font-sans text-body text-text-secondary"
      data-testid="measure-ledger-empty"
    >
      暂无测量记录，请在画布拾取测量点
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
              <span class="font-sans text-meta font-medium leading-none text-focus-accent tabular-nums shrink-0">
                M{{ index + 1 }}
              </span>
              <Badge class="leading-none">{{ MEASURE_TOOL_LABELS[item.record.kind] }}</Badge>
              <span class="font-sans text-meta leading-none text-text-secondary truncate">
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

          <div class="font-sans text-body font-medium leading-snug text-foreground tabular-nums break-all">
            {{ formatEvaluatedPrimary(item) }}
          </div>

          <div
            v-if="formatEvaluatedSecondary(item)"
            class="font-sans text-meta leading-normal text-text-secondary tabular-nums break-all"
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
