<script setup lang="ts">
import {
  RiArrowLeftRightLine,
  RiCloseLine,
  RiCompasses2Line,
  RiCrosshair2Line,
  RiInformationLine,
  RiListCheck2,
  RiPercentLine,
  RiRoundedCorner,
  RiRulerLine,
  RiShapeLine,
} from '@remixicon/vue';
import type { MeasureToolKind } from '@xcad/sdk';
import { computed, nextTick, ref, watch, type Component } from 'vue';
import { Button, IconButton } from './ui/button';
import { Switch } from './ui/switch';

type MeasureRadioToolId = 'length' | 'area' | 'coordinate' | 'arc' | 'angle';

interface MeasureRadioToolItem {
  id: MeasureRadioToolId;
  label: string;
  icon: Component;
}

const RADIO_TOOL_ITEMS: readonly MeasureRadioToolItem[] = [
  { id: 'length', label: '测量长度', icon: RiArrowLeftRightLine },
  { id: 'area', label: '测量面积', icon: RiShapeLine },
  { id: 'coordinate', label: '测量坐标', icon: RiCrosshair2Line },
  { id: 'arc', label: '测量弧长', icon: RiRoundedCorner },
  { id: 'angle', label: '测量角度', icon: RiCompasses2Line },
];

const props = withDefaults(
  defineProps<{
    open: boolean;
    activeMode: MeasureToolKind;
    scaleDrawerOpen: boolean;
    calibrationFactor: number;
    activeSpaceBadge?: string | null;
    ledgerOpen: boolean;
    itemCount: number;
    twoPointCalActive?: boolean;
    hintText?: string | null;
  }>(),
  {
    activeSpaceBadge: null,
    twoPointCalActive: false,
    hintText: null,
  },
);

const emit = defineEmits<{
  collapse: [];
  'update:activeMode': [mode: MeasureToolKind];
  'update:scaleDrawerOpen': [open: boolean];
  'update:calibrationFactor': [factor: number];
  'update:ledgerOpen': [open: boolean];
  startTwoPointPick: [];
}>();

function formatScaleFactorInput(factor: number): string {
  if (!Number.isFinite(factor) || factor <= 0) return '1';
  if (factor < 1e-4) {
    return Number(factor.toPrecision(4)).toString();
  }
  return Number(factor.toFixed(6)).toString();
}

const radioButtonRefs = ref<(HTMLButtonElement | null)[]>([]);
const scaleInputText = ref<string>(formatScaleFactorInput(props.calibrationFactor));
const scaleInputDirty = ref<boolean>(false);

watch(
  () => props.calibrationFactor,
  (nextFactor) => {
    const parsedCurrent = Number(scaleInputText.value);
    if (
      !Number.isFinite(parsedCurrent) ||
      Math.abs(parsedCurrent - nextFactor) > 1e-12 * Math.max(1, Math.abs(nextFactor))
    ) {
      scaleInputText.value = formatScaleFactorInput(nextFactor);
    }
    scaleInputDirty.value = false;
  },
);

const activeRadioId = computed<MeasureRadioToolId>(() => {
  if (props.activeMode === 'polyline') return 'length';
  if (
    props.activeMode === 'length' ||
    props.activeMode === 'area' ||
    props.activeMode === 'coordinate' ||
    props.activeMode === 'arc' ||
    props.activeMode === 'angle'
  ) {
    return props.activeMode;
  }
  return 'length';
});

const showScaleReset = computed<boolean>(
  () => Number.isFinite(props.calibrationFactor) && Math.abs(props.calibrationFactor - 1) >= 1e-6,
);

const effectiveHint = computed<string>(() => {
  if (props.hintText && props.hintText.trim().length > 0) {
    return props.hintText;
  }
  switch (props.activeMode) {
    case 'area':
      return '依次拾取多边形顶点，双击或右键闭合计算面积';
    case 'coordinate':
      return '捕捉任意端点或交点，读取世界坐标系 (X, Y)';
    case 'arc':
      return '单击圆弧图元，或依次拾取起点、端点、弧上一点';
    case 'angle':
      return '依次拾取角顶点与两条边方向点，测量夹角';
    default:
      return '点击图纸两点，测量直线段净距';
  }
});

function setRadioButtonRef(index: number, el: unknown): void {
  radioButtonRefs.value[index] = el instanceof HTMLButtonElement ? el : null;
}

function handleSelectTool(id: MeasureRadioToolId): void {
  if (props.scaleDrawerOpen) {
    emit('update:scaleDrawerOpen', false);
  }
  emit('update:activeMode', id);
}

function handleRadioKeydown(ev: KeyboardEvent, index: number): void {
  if (ev.altKey || ev.ctrlKey || ev.metaKey) return;
  const total = RADIO_TOOL_ITEMS.length;
  let nextIdx: number | null = null;
  if (ev.key === 'ArrowRight' || ev.key === 'ArrowDown') {
    nextIdx = (index + 1) % total;
  } else if (ev.key === 'ArrowLeft' || ev.key === 'ArrowUp') {
    nextIdx = (index - 1 + total) % total;
  } else if (ev.key === 'Home') {
    nextIdx = 0;
  } else if (ev.key === 'End') {
    nextIdx = total - 1;
  }
  if (nextIdx === null) return;
  ev.preventDefault();
  const nextTool = RADIO_TOOL_ITEMS[nextIdx];
  if (!nextTool) return;
  handleSelectTool(nextTool.id);
  void nextTick(() => {
    radioButtonRefs.value[nextIdx]?.focus({ preventScroll: true });
  });
}

function handleToggleScaleDrawer(): void {
  emit('update:scaleDrawerOpen', !props.scaleDrawerOpen);
}

function handleScaleInput(ev: Event): void {
  scaleInputText.value = (ev.target as HTMLInputElement).value;
  scaleInputDirty.value = true;
}

function commitOrRevertScaleInput(): void {
  if (!scaleInputDirty.value) return;
  const trimmed = scaleInputText.value.trim();
  const parsed = trimmed.length > 0 ? Number(trimmed) : Number.NaN;
  if (!Number.isFinite(parsed) || parsed <= 0) {
    scaleInputText.value = formatScaleFactorInput(props.calibrationFactor);
  } else {
    scaleInputText.value = formatScaleFactorInput(parsed);
    emit('update:calibrationFactor', parsed);
  }
  scaleInputDirty.value = false;
}

function handleScaleBlur(): void {
  commitOrRevertScaleInput();
}

function handleScaleKeydown(ev: KeyboardEvent): void {
  if (ev.key === 'Enter') {
    ev.preventDefault();
    commitOrRevertScaleInput();
  }
}

function handleScaleReset(): void {
  scaleInputDirty.value = false;
  scaleInputText.value = '1';
  emit('update:calibrationFactor', 1);
}
</script>

<template>
  <aside
    v-if="open"
    aria-labelledby="measure-subpanel-title"
    class="fixed left-[90px] top-[max(var(--xcad-topbar-offset,60px),var(--xcad-left-rail-top,calc(50dvh-218px)))] z-[26] w-[208px] max-h-[calc(100dvh-max(var(--xcad-topbar-offset,60px),var(--xcad-left-rail-top,160px))-72px)] flex flex-col overflow-hidden bg-surface-elevated backdrop-blur-lg border border-border rounded-lg shadow-window max-[640px]:left-[78px] max-[640px]:top-[var(--xcad-topbar-offset,148px)] max-[640px]:w-[min(208px,calc(100vw-90px))] max-[640px]:max-h-[calc(100dvh-var(--xcad-topbar-offset,148px)-76px)]"
    data-testid="measure-tool-subpanel"
  >
    <!-- Header -->
    <div class="flex items-center justify-between gap-2 px-3 py-2 border-b border-border shrink-0">
      <div class="flex items-center gap-1.5 min-w-0">
        <RiRulerLine class="w-[15px] h-[15px] text-focus-accent shrink-0" aria-hidden="true" />
        <h2 id="measure-subpanel-title" class="m-0 text-section font-medium text-foreground truncate">测量</h2>
      </div>
      <IconButton
        label="关闭测量面板"
        data-testid="btn-measure-subpanel-collapse"
        @click="emit('collapse')"
      >
        <RiCloseLine class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
      </IconButton>
    </div>

    <div class="xcad-scroller flex flex-col gap-2.5 p-2.5 overflow-y-auto min-h-0 flex-1">
      <!-- 1. 2x3 Grid: Pure 5-tool Radiogroup + 6th Scale Disclosure Toggle -->
      <div class="grid grid-cols-2 gap-1.5">
        <div role="radiogroup" aria-label="测量功能选择" class="contents">
          <button
            v-for="(item, idx) in RADIO_TOOL_ITEMS"
            :key="item.id"
            :ref="(el) => setRadioButtonRef(idx, el)"
            type="button"
            role="radio"
            :aria-checked="activeRadioId === item.id ? 'true' : 'false'"
            :tabindex="activeRadioId === item.id ? 0 : -1"
            :data-testid="`measure-mode-${item.id}`"
            class="flex flex-col items-center justify-center gap-1 rounded-sm border px-1.5 py-2 text-control transition-colors duration-150 ease-out cursor-pointer focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus-accent-border"
            :class="
              activeRadioId === item.id
                ? 'border-focus-accent-border bg-focus-accent-surface text-focus-accent font-medium'
                : 'border-border bg-surface-dim text-text-secondary hover:border-outline hover:bg-surface-hover hover:text-foreground'
            "
            @click="handleSelectTool(item.id)"
            @keydown="handleRadioKeydown($event, idx)"
          >
            <component :is="item.icon" class="w-[16px] h-[16px] shrink-0" aria-hidden="true" />
            <span class="whitespace-nowrap leading-tight">{{ item.label }}</span>
          </button>
        </div>

        <button
          type="button"
          :aria-expanded="scaleDrawerOpen ? 'true' : 'false'"
          aria-controls="measure-scale-drawer"
          data-testid="measure-mode-scale"
          class="flex flex-col items-center justify-center gap-1 rounded-sm border px-1.5 py-2 text-control transition-colors duration-150 ease-out cursor-pointer focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus-accent-border"
          :class="
            scaleDrawerOpen
              ? 'border-outline bg-surface-container text-foreground font-medium'
              : 'border-border bg-surface-dim text-text-secondary hover:border-outline hover:bg-surface-hover hover:text-foreground'
          "
          @click="handleToggleScaleDrawer"
        >
          <RiPercentLine class="w-[16px] h-[16px] shrink-0" aria-hidden="true" />
          <span class="whitespace-nowrap leading-tight">设置比例</span>
        </button>
      </div>

      <!-- 2. Dynamic Operation Hint Bar -->
      <div class="flex items-start gap-1.5 rounded-sm bg-surface-dim px-2 py-1.5">
        <RiInformationLine
          class="w-[13px] h-[13px] text-focus-accent shrink-0 mt-0.5"
          aria-hidden="true"
        />
        <p
          class="m-0 text-meta leading-relaxed text-text-secondary"
          data-testid="measure-hint-text"
        >
          {{ effectiveHint }}
        </p>
      </div>

      <!-- 3. Collapsible Scale Calibration Drawer -->
      <div
        v-if="scaleDrawerOpen"
        id="measure-scale-drawer"
        class="flex flex-col gap-2 pt-2 border-t border-border"
        data-testid="measure-scale-drawer"
      >
        <div
          v-if="activeSpaceBadge"
          class="flex items-center justify-between gap-2 min-w-0"
          data-testid="measure-scale-space-badge"
        >
          <span class="font-sans text-meta leading-none text-text-secondary shrink-0">空间</span>
          <span class="font-sans text-meta leading-none font-medium text-foreground truncate">
            {{ activeSpaceBadge }}
          </span>
        </div>

        <div class="flex items-center justify-between gap-1.5 min-w-0">
          <span class="font-sans text-meta leading-none text-text-secondary shrink-0">比例</span>
          <label
            for="measure-scale-input"
            class="flex flex-1 min-w-0 h-7 cursor-text items-center gap-1 rounded-sm border border-border bg-surface-container px-2 focus-within:border-focus-accent-border"
          >
            <span class="shrink-0 whitespace-nowrap font-sans text-control leading-none text-text-secondary tabular-nums select-none">
              1 :
            </span>
            <input
              id="measure-scale-input"
              :value="scaleInputText"
              type="text"
              inputmode="decimal"
              placeholder="1"
              aria-label="图纸测量比例分母"
              class="w-full min-w-0 flex-1 bg-transparent text-left font-sans text-control leading-none text-foreground tabular-nums focus:outline-none border-0 p-0"
              data-testid="measure-scale-input"
              @input="handleScaleInput"
              @blur="handleScaleBlur"
              @keydown="handleScaleKeydown"
            />
          </label>
          <button
            v-if="showScaleReset"
            type="button"
            data-testid="btn-measure-scale-reset"
            class="shrink-0 h-7 px-1.5 rounded-sm border border-border bg-surface-dim font-sans text-meta leading-none text-text-secondary hover:border-outline hover:bg-surface-hover hover:text-foreground cursor-pointer transition-colors duration-150 ease-out focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-focus-accent-border"
            @click="handleScaleReset"
          >
            重置
          </button>
        </div>

        <Button
          variant="outline"
          size="sm"
          :pressed="twoPointCalActive"
          active-tone="focus"
          class="w-full min-h-7 justify-center gap-1.5"
          data-testid="btn-measure-two-point-cal"
          @click="emit('startTwoPointPick')"
        >
          <RiCrosshair2Line class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
          <span>两点拾取校准</span>
        </Button>
      </div>
    </div>

    <!-- 4. Sticky Bottom Measurement Ledger Switch Row -->
    <div class="flex items-center justify-between gap-2 px-3 py-2 border-t border-border shrink-0">
      <div class="flex items-center gap-1.5 min-w-0">
        <RiListCheck2 class="w-[14px] h-[14px] text-text-secondary shrink-0" aria-hidden="true" />
        <span class="text-control leading-none text-foreground whitespace-nowrap">测量台账</span>
        <span
          class="font-sans text-control leading-none text-text-secondary tabular-nums shrink-0"
          data-testid="measure-subpanel-ledger-count"
        >{{ itemCount }}</span>
      </div>
      <Switch
        :model-value="ledgerOpen"
        tone="focus"
        aria-label="显示或隐藏测量台账"
        data-testid="toggle-measure-ledger"
        @update:model-value="emit('update:ledgerOpen', $event)"
      />
    </div>
  </aside>
</template>
