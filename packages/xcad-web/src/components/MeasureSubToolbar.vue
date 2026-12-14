<script setup lang="ts">
import {
  RiCloseLine,
  RiCompass3Line,
  RiDraftLine,
  RiEqualizerLine,
  RiListCheck2,
  RiMapPinLine,
  RiRouteLine,
  RiRulerLine,
  RiShapeLine,
} from '@remixicon/vue';
import type { MeasureDisplayUnit, MeasureToolKind } from '@xcad/sdk';
import { computed, type Component } from 'vue';
import { Badge } from './ui/badge';
import { Button, IconButton } from './ui/button';
import { Select, type SelectOption } from './ui/select';
import { ToggleGroup, ToggleGroupItem } from './ui/toggle-group';
import { FloatingToolbar, ToolbarSeparator } from './ui/toolbar';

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

const UNIT_OPTIONS: readonly SelectOption[] = [
  { value: 'mm', label: 'mm' },
  { value: 'cm', label: 'cm' },
  { value: 'm', label: 'm' },
  { value: 'in', label: 'in' },
  { value: 'ft', label: 'ft' },
];

const props = defineProps<{
  activeMode: MeasureToolKind;
  areaMode: 'ring' | 'polygon';
  angleMode: 'two-line' | 'three-point';
  displayUnit: MeasureDisplayUnit;
  calibrationFactor: number;
  ledgerOpen: boolean;
  itemCount: number;
  hintText?: string | null;
}>();

const emit = defineEmits<{
  'update:activeMode': [mode: MeasureToolKind];
  'update:areaMode': [mode: 'ring' | 'polygon'];
  'update:angleMode': [mode: 'two-line' | 'three-point'];
  'update:displayUnit': [unit: MeasureDisplayUnit];
  openCalibration: [];
  toggleLedger: [];
  exit: [];
}>();

const calibrationBadgeText = computed(() => {
  if (Math.abs(props.calibrationFactor - 1) < 1e-6) {
    return '比例';
  }
  return `×${props.calibrationFactor.toFixed(2)}`;
});

function handleUnitChange(val: string): void {
  if (val === 'mm' || val === 'cm' || val === 'm' || val === 'in' || val === 'ft') {
    emit('update:displayUnit', val);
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
  <div
    class="fixed top-[var(--xcad-topbar-offset,60px)] left-1/2 -translate-x-1/2 z-[24] flex flex-col items-center gap-1.5 w-max max-w-[calc(100vw-24px)] pointer-events-none"
    data-testid="measure-sub-toolbar-wrapper"
  >
    <FloatingToolbar
      label="测量工具子栏"
      class="measure-sub-toolbar flex-nowrap overflow-x-auto max-w-full"
      data-testid="measure-sub-toolbar"
    >
      <Button
        v-for="mode in MODE_OPTIONS"
        :key="mode.id"
        variant="ghost"
        size="sm"
        :pressed="activeMode === mode.id"
        class="min-h-7 px-1.5 py-0.5 gap-1 whitespace-nowrap shrink-0"
        :data-testid="`measure-mode-${mode.id}`"
        @click="emit('update:activeMode', mode.id)"
      >
        <component :is="mode.icon" class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
        <span>{{ mode.label }}</span>
      </Button>

      <template v-if="activeMode === 'area'">
        <ToolbarSeparator />
        <ToggleGroup
          :model-value="areaMode"
          label="面积拾取模式"
          class="shrink-0"
          @update:model-value="handleAreaModeChange"
        >
          <ToggleGroupItem value="ring" class="whitespace-nowrap" data-testid="measure-area-mode-ring">
            闭合区
          </ToggleGroupItem>
          <ToggleGroupItem value="polygon" class="whitespace-nowrap" data-testid="measure-area-mode-polygon">
            多边形
          </ToggleGroupItem>
        </ToggleGroup>
      </template>

      <template v-else-if="activeMode === 'angle'">
        <ToolbarSeparator />
        <ToggleGroup
          :model-value="angleMode"
          label="角度拾取模式"
          class="shrink-0"
          @update:model-value="handleAngleModeChange"
        >
          <ToggleGroupItem value="two-line" class="whitespace-nowrap" data-testid="measure-angle-mode-two-line">
            两线
          </ToggleGroupItem>
          <ToggleGroupItem value="three-point" class="whitespace-nowrap" data-testid="measure-angle-mode-three-point">
            三点
          </ToggleGroupItem>
        </ToggleGroup>
      </template>

      <ToolbarSeparator />

      <Select
        :model-value="displayUnit"
        :options="UNIT_OPTIONS"
        numeric
        aria-label="测量显示单位"
        class="min-h-7 py-0 px-1.5 text-control shrink-0"
        data-testid="measure-unit-select"
        @update:model-value="handleUnitChange"
      />

      <Button
        variant="ghost"
        size="sm"
        class="min-h-7 px-1.5 py-0.5 gap-1 whitespace-nowrap shrink-0"
        aria-label="比例校准与精度设置"
        data-testid="btn-measure-calibration"
        @click="emit('openCalibration')"
      >
        <RiEqualizerLine class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
        <span class="font-mono tabular-nums">{{ calibrationBadgeText }}</span>
      </Button>

      <Button
        variant="ghost"
        size="sm"
        :pressed="ledgerOpen"
        class="min-h-7 px-1.5 py-0.5 gap-1 whitespace-nowrap shrink-0"
        aria-label="测量台账"
        :aria-expanded="ledgerOpen"
        data-testid="btn-measure-ledger"
        @click="emit('toggleLedger')"
      >
        <RiListCheck2 class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
        <span>台账</span>
        <Badge mono>{{ itemCount }}</Badge>
      </Button>

      <ToolbarSeparator />

      <IconButton
        label="退出测量模式"
        class="min-w-7 min-h-7 shrink-0"
        data-testid="btn-measure-exit"
        @click="emit('exit')"
      >
        <RiCloseLine class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
      </IconButton>
    </FloatingToolbar>

    <div
      v-if="hintText"
      class="pointer-events-none px-2.5 py-1 rounded-sm bg-surface-elevated border border-border shadow-capsule text-meta text-text-secondary whitespace-nowrap"
      data-testid="measure-hint-pill"
    >
      {{ hintText }}
    </div>
  </div>
</template>
