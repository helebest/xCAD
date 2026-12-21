<script setup lang="ts">
import {
  RiArrowLeftRightLine,
  RiArrowLeftSLine,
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
import { computed, ref, watch, type Component } from 'vue';
import { Badge } from './ui/badge';
import { Button, IconButton } from './ui/button';
import { Switch } from './ui/switch';
import { ToggleGroup, ToggleGroupItem } from './ui/toggle-group';

type SubPanelGridItemId = 'length' | 'area' | 'coordinate' | 'arc' | 'angle' | 'scale';

interface SubPanelGridItem {
  id: SubPanelGridItemId;
  label: string;
  icon: Component;
}

const GRID_ITEMS: readonly SubPanelGridItem[] = [
  { id: 'length', label: '测量长度', icon: RiArrowLeftRightLine },
  { id: 'area', label: '测量面积', icon: RiShapeLine },
  { id: 'coordinate', label: '测量坐标', icon: RiCrosshair2Line },
  { id: 'arc', label: '测量弧长', icon: RiRoundedCorner },
  { id: 'angle', label: '测量角度', icon: RiCompasses2Line },
  { id: 'scale', label: '设置比例', icon: RiPercentLine },
];

const props = withDefaults(
  defineProps<{
    open: boolean;
    activeMode: MeasureToolKind;
    scaleDrawerOpen: boolean;
    areaMode: 'ring' | 'polygon';
    angleMode: 'two-line' | 'three-point';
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
  'update:areaMode': [mode: 'ring' | 'polygon'];
  'update:angleMode': [mode: 'two-line' | 'three-point'];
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

const activeGridId = computed<SubPanelGridItemId>(() => {
  if (props.scaleDrawerOpen || props.twoPointCalActive) return 'scale';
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

const effectiveHint = computed<string>(() => {
  if (props.hintText && props.hintText.trim().length > 0) {
    return props.hintText;
  }
  if (props.scaleDrawerOpen) {
    return '输入图纸比例（默认 1:1），或使用两点拾取校准';
  }
  switch (props.activeMode) {
    case 'area':
      return props.areaMode === 'polygon'
        ? '依次拾取多边形顶点，双击或右键闭合计算面积'
        : '单击闭合图元或填充区域内部，自动计算面积';
    case 'coordinate':
      return '捕捉任意端点或交点，读取世界坐标系 (X, Y)';
    case 'arc':
      return '单击圆弧图元，或依次拾取起点、端点、弧上一点';
    case 'angle':
      return props.angleMode === 'three-point'
        ? '依次拾取角顶点与两条边方向点，测量夹角'
        : '依次选择两条相交直线，测量夹角';
    default:
      return '点击图纸两点，测量直线段净距';
  }
});

function handleSelectGridItem(id: SubPanelGridItemId): void {
  if (id === 'scale') {
    emit('update:scaleDrawerOpen', !props.scaleDrawerOpen);
    return;
  }
  if (props.scaleDrawerOpen) {
    emit('update:scaleDrawerOpen', false);
  }
  emit('update:activeMode', id);
}

function commitScaleInput(raw: string): void {
  const parsed = Number(raw);
  if (Number.isFinite(parsed) && parsed > 0) {
    emit('update:calibrationFactor', parsed);
  }
}

function handleScaleInput(ev: Event): void {
  const val = (ev.target as HTMLInputElement).value;
  scaleInputText.value = val;
  scaleInputDirty.value = true;
  commitScaleInput(val);
}

function handleScaleBlur(): void {
  if (!scaleInputDirty.value) return;
  const parsed = Number(scaleInputText.value);
  if (!Number.isFinite(parsed) || parsed <= 0) {
    scaleInputText.value = formatScaleFactorInput(props.calibrationFactor);
  } else {
    commitScaleInput(scaleInputText.value);
  }
  scaleInputDirty.value = false;
}

function handleScaleKeydown(ev: KeyboardEvent): void {
  if (ev.key === 'Enter') {
    ev.preventDefault();
    if (scaleInputDirty.value) {
      const parsed = Number(scaleInputText.value);
      if (!Number.isFinite(parsed) || parsed <= 0) {
        scaleInputText.value = formatScaleFactorInput(props.calibrationFactor);
      } else {
        commitScaleInput(scaleInputText.value);
      }
      scaleInputDirty.value = false;
    }
  }
}

function handleLengthModeChange(val: string): void {
  if (val === 'length' || val === 'polyline') {
    emit('update:activeMode', val);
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
</script>

<template>
  <aside
    v-if="open"
    aria-label="测量工具子面板"
    class="fixed left-[90px] top-[max(var(--xcad-topbar-offset,60px),var(--xcad-left-rail-top,calc(50dvh-218px)))] z-[26] w-[208px] max-h-[calc(100dvh-max(var(--xcad-topbar-offset,60px),var(--xcad-left-rail-top,160px))-72px)] flex flex-col overflow-hidden bg-surface-elevated backdrop-blur-lg border border-border rounded-lg shadow-window max-[640px]:left-[78px] max-[640px]:top-[var(--xcad-topbar-offset,148px)] max-[640px]:w-[min(208px,calc(100vw-90px))] max-[640px]:max-h-[calc(100dvh-var(--xcad-topbar-offset,148px)-76px)]"
    data-testid="measure-tool-subpanel"
  >
    <!-- Header -->
    <div class="flex items-center justify-between gap-2 px-3 py-2 border-b border-border shrink-0">
      <div class="flex items-center gap-1.5 min-w-0">
        <RiRulerLine class="w-[15px] h-[15px] text-focus-accent shrink-0" aria-hidden="true" />
        <h2 class="m-0 text-section font-medium text-foreground truncate">测量</h2>
      </div>
      <IconButton
        label="收起测量子面板"
        data-testid="btn-measure-subpanel-collapse"
        @click="emit('collapse')"
      >
        <RiArrowLeftSLine class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
      </IconButton>
    </div>

    <div class="flex flex-col gap-2.5 p-2.5 overflow-y-auto">
      <!-- 1. 2x3 Measurement Tool Radiogroup -->
      <div class="grid grid-cols-2 gap-1.5" role="radiogroup" aria-label="测量功能选择">
        <button
          v-for="item in GRID_ITEMS"
          :key="item.id"
          type="button"
          role="radio"
          :aria-checked="activeGridId === item.id ? 'true' : 'false'"
          :data-testid="`measure-mode-${item.id}`"
          class="flex flex-col items-center justify-center gap-1 rounded-sm border px-1.5 py-2 text-control transition-colors duration-150 ease-out cursor-pointer focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus-accent-border"
          :class="
            activeGridId === item.id
              ? 'border-focus-accent-border bg-focus-accent-surface text-focus-accent font-medium'
              : 'border-border bg-surface-dim text-text-secondary hover:border-outline hover:bg-surface-hover hover:text-foreground'
          "
          @click="handleSelectGridItem(item.id)"
        >
          <component :is="item.icon" class="w-[16px] h-[16px] shrink-0" aria-hidden="true" />
          <span class="whitespace-nowrap leading-tight">{{ item.label }}</span>
        </button>
      </div>

      <!-- Compact sub-mode toggle for Length / Area / Angle when active -->
      <div
        v-if="!scaleDrawerOpen && !twoPointCalActive && (activeMode === 'length' || activeMode === 'polyline')"
        class="flex items-center justify-between gap-1.5"
      >
        <span class="text-meta text-text-secondary shrink-0">方式</span>
        <ToggleGroup
          :model-value="activeMode"
          label="长度测量模式"
          @update:model-value="handleLengthModeChange"
        >
          <ToggleGroupItem
            value="length"
            class="whitespace-nowrap"
            data-testid="measure-length-mode-single"
          >
            单段
          </ToggleGroupItem>
          <ToggleGroupItem
            value="polyline"
            class="whitespace-nowrap"
            data-testid="measure-mode-polyline"
          >
            连续
          </ToggleGroupItem>
        </ToggleGroup>
      </div>

      <div
        v-else-if="!scaleDrawerOpen && !twoPointCalActive && activeMode === 'area'"
        class="flex items-center justify-between gap-1.5"
      >
        <span class="text-meta text-text-secondary shrink-0">拾取</span>
        <ToggleGroup
          :model-value="areaMode"
          label="面积拾取模式"
          @update:model-value="handleAreaModeChange"
        >
          <ToggleGroupItem
            value="polygon"
            class="whitespace-nowrap"
            data-testid="measure-area-mode-polygon"
          >
            多边形
          </ToggleGroupItem>
          <ToggleGroupItem
            value="ring"
            class="whitespace-nowrap"
            data-testid="measure-area-mode-ring"
          >
            闭合区
          </ToggleGroupItem>
        </ToggleGroup>
      </div>

      <div
        v-else-if="!scaleDrawerOpen && !twoPointCalActive && activeMode === 'angle'"
        class="flex items-center justify-between gap-1.5"
      >
        <span class="text-meta text-text-secondary shrink-0">拾取</span>
        <ToggleGroup
          :model-value="angleMode"
          label="角度拾取模式"
          @update:model-value="handleAngleModeChange"
        >
          <ToggleGroupItem
            value="three-point"
            class="whitespace-nowrap"
            data-testid="measure-angle-mode-three-point"
          >
            三点
          </ToggleGroupItem>
          <ToggleGroupItem
            value="two-line"
            class="whitespace-nowrap"
            data-testid="measure-angle-mode-two-line"
          >
            两线
          </ToggleGroupItem>
        </ToggleGroup>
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
        class="flex flex-col gap-2 pt-2 border-t border-border"
        data-testid="measure-scale-drawer"
      >
        <div
          v-if="activeSpaceBadge"
          class="flex items-center justify-between gap-1 text-meta text-text-secondary"
          data-testid="measure-scale-space-badge"
        >
          <span class="shrink-0">空间</span>
          <span class="font-mono text-foreground truncate">{{ activeSpaceBadge }}</span>
        </div>

        <label
          for="measure-scale-input"
          class="flex min-w-0 cursor-text items-center justify-center gap-1.5 rounded-sm border border-border bg-surface-container px-2.5 py-1.5 focus-within:border-focus-accent-border"
        >
          <span class="shrink-0 whitespace-nowrap font-mono text-control text-text-secondary tabular-nums select-none">
            1 :
          </span>
          <input
            id="measure-scale-input"
            :value="scaleInputText"
            type="number"
            min="0.0001"
            step="any"
            placeholder="1"
            aria-label="图纸比例分母"
            class="w-16 bg-transparent text-left font-mono text-control text-foreground tabular-nums focus:outline-none border-0 p-0"
            data-testid="measure-scale-input"
            @input="handleScaleInput"
            @blur="handleScaleBlur"
            @keydown="handleScaleKeydown"
          />
        </label>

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

      <!-- 4. Bottom Measurement Ledger Switch Row -->
      <div class="flex items-center justify-between gap-2 border-t border-border pt-2">
        <div class="flex items-center gap-1.5 min-w-0">
          <RiListCheck2 class="w-[14px] h-[14px] text-text-secondary shrink-0" aria-hidden="true" />
          <span class="text-control text-foreground whitespace-nowrap">测量台账</span>
          <Badge mono data-testid="measure-subpanel-ledger-count">{{ itemCount }}</Badge>
        </div>
        <Switch
          :model-value="ledgerOpen"
          tone="focus"
          aria-label="显示或隐藏测量台账"
          data-testid="toggle-measure-ledger"
          @update:model-value="emit('update:ledgerOpen', $event)"
        />
      </div>
    </div>
  </aside>
</template>
