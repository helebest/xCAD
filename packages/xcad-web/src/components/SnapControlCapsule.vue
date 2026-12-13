<script setup lang="ts">
import { RiArrowUpSLine, RiCrosshair2Line } from '@remixicon/vue';
import {
  SNAP_MASK_ALL,
  SNAP_MASK_CENTER,
  SNAP_MASK_ENDPOINT,
  SNAP_MASK_INTERSECTION,
  SNAP_MASK_MIDPOINT,
  SNAP_MASK_NEAREST,
  SNAP_MASK_PERPENDICULAR,
  SNAP_MASK_QUADRANT,
  type SnapKindName,
} from '@xcad/sdk';
import { computed, ref } from 'vue';
import { SNAP_KIND_LABELS, SNAP_KIND_SYMBOLS } from '../snap-overlay';
import { Badge } from './ui/badge';
import { Button, IconButton } from './ui/button';
import { Popover } from './ui/popover';
import { Slider } from './ui/slider';
import { Switch } from './ui/switch';
import { ToolbarSeparator } from './ui/toolbar';

interface SnapModeDescriptor {
  id: SnapKindName;
  bit: number;
  label: string;
  symbol: string;
}

const SNAP_MODES: readonly SnapModeDescriptor[] = [
  {
    id: 'endpoint',
    bit: SNAP_MASK_ENDPOINT,
    label: SNAP_KIND_LABELS.endpoint,
    symbol: SNAP_KIND_SYMBOLS.endpoint,
  },
  {
    id: 'midpoint',
    bit: SNAP_MASK_MIDPOINT,
    label: SNAP_KIND_LABELS.midpoint,
    symbol: SNAP_KIND_SYMBOLS.midpoint,
  },
  {
    id: 'center',
    bit: SNAP_MASK_CENTER,
    label: SNAP_KIND_LABELS.center,
    symbol: SNAP_KIND_SYMBOLS.center,
  },
  {
    id: 'quadrant',
    bit: SNAP_MASK_QUADRANT,
    label: SNAP_KIND_LABELS.quadrant,
    symbol: SNAP_KIND_SYMBOLS.quadrant,
  },
  {
    id: 'intersection',
    bit: SNAP_MASK_INTERSECTION,
    label: SNAP_KIND_LABELS.intersection,
    symbol: SNAP_KIND_SYMBOLS.intersection,
  },
  {
    id: 'perpendicular',
    bit: SNAP_MASK_PERPENDICULAR,
    label: SNAP_KIND_LABELS.perpendicular,
    symbol: SNAP_KIND_SYMBOLS.perpendicular,
  },
  {
    id: 'nearest',
    bit: SNAP_MASK_NEAREST,
    label: SNAP_KIND_LABELS.nearest,
    symbol: SNAP_KIND_SYMBOLS.nearest,
  },
];

const props = withDefaults(
  defineProps<{
    enabled: boolean;
    mask: number;
    aperturePx: number;
    hasBasePoint?: boolean;
    open?: boolean | null;
    useExternalPanel?: boolean;
  }>(),
  {
    hasBasePoint: false,
    open: null,
    useExternalPanel: false,
  },
);

const emit = defineEmits<{
  'update:enabled': [value: boolean];
  'update:mask': [value: number];
  'update:aperturePx': [value: number];
  'update:open': [value: boolean];
  'escape-close': [];
  'clear-base-point': [];
}>();

const internalOpen = ref(false);
const popoverOpen = computed<boolean>({
  get: () => (props.open !== null ? props.open : internalOpen.value),
  set: (val: boolean) => {
    internalOpen.value = val;
    emit('update:open', val);
  },
});

const activeModeCount = computed(() =>
  SNAP_MODES.reduce((acc, mode) => acc + ((props.mask & mode.bit) !== 0 ? 1 : 0), 0),
);

function isModeEnabled(bit: number): boolean {
  return (props.mask & bit) !== 0;
}

function toggleMode(bit: number, checked: boolean): void {
  const next = checked ? (props.mask | bit) & SNAP_MASK_ALL : props.mask & ~bit;
  emit('update:mask', next);
}

function handleSelectAll(): void {
  emit('update:mask', SNAP_MASK_ALL);
}

function handleClearAll(): void {
  emit('update:mask', 0);
}
</script>

<template>
  <div
    class="pointer-events-auto shrink-0 inline-flex items-center gap-0.5 p-1 bg-surface backdrop-blur-md border border-border rounded-md shadow-capsule max-[640px]:p-0.5"
    data-testid="snap-control-capsule"
  >
    <Button
      variant="ghost"
      active-tone="focus"
      size="md"
      :pressed="enabled"
      aria-label="对象捕捉 (F3)"
      class="min-h-7 px-2 py-0.5 gap-1.5"
      data-testid="btn-osnap-toggle"
      @click="emit('update:enabled', !enabled)"
    >
      <RiCrosshair2Line class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
      <span class="max-[640px]:hidden">捕捉</span>
      <span
        class="font-mono text-meta tabular-nums max-[1024px]:hidden"
        :class="enabled ? 'text-focus-accent' : 'text-text-secondary'"
        data-testid="osnap-status-text"
      >
        {{ enabled ? `已开启 ${activeModeCount} 项` : '已关闭' }}
      </span>
      <span
        class="font-mono text-meta tabular-nums"
        :class="enabled ? 'text-focus-accent' : 'text-text-secondary'"
      >
        F3
      </span>
    </Button>

    <ToolbarSeparator class="h-[14px]" />

    <IconButton
      v-if="useExternalPanel"
      label="捕捉模式设置"
      :pressed="popoverOpen"
      class="min-w-7 min-h-7"
      data-testid="btn-osnap-settings"
      @click="popoverOpen = !popoverOpen"
    >
      <RiArrowUpSLine
        class="w-[15px] h-[15px] shrink-0 transition-transform duration-150 ease-out motion-reduce:transition-none"
        :class="popoverOpen ? 'rotate-180' : ''"
        aria-hidden="true"
      />
    </IconButton>

    <Popover
      v-else
      v-model:open="popoverOpen"
      side="top"
      align="end"
      :side-offset="8"
      content-class="w-[252px] max-w-[calc(100vw-24px)] p-0 overflow-hidden"
      ignore-outside-selector='[data-testid="tool-snap"]'
      @escape-close="emit('escape-close')"
    >
      <template #trigger>
        <IconButton
          label="捕捉模式设置"
          :pressed="popoverOpen"
          class="min-w-7 min-h-7"
          data-testid="btn-osnap-settings"
        >
          <RiArrowUpSLine
            class="w-[15px] h-[15px] shrink-0 transition-transform duration-150 ease-out motion-reduce:transition-none"
            :class="popoverOpen ? 'rotate-180' : ''"
            aria-hidden="true"
          />
        </IconButton>
      </template>

      <div class="flex flex-col" data-testid="osnap-popover">
        <div class="flex items-center justify-between gap-2 px-3 py-2 border-b border-border">
          <div class="inline-flex items-center gap-1.5 min-w-0">
            <span class="text-control font-medium text-foreground whitespace-nowrap">对象捕捉</span>
            <Badge mono data-testid="osnap-active-count">{{ activeModeCount }}/7</Badge>
          </div>
          <div class="inline-flex items-center gap-1 shrink-0">
            <Button
              variant="subtle"
              size="sm"
              class="min-h-6 px-1.5 py-0 text-meta"
              data-testid="btn-osnap-select-all"
              @click="handleSelectAll"
            >
              全选
            </Button>
            <Button
              variant="subtle"
              size="sm"
              class="min-h-6 px-1.5 py-0 text-meta"
              data-testid="btn-osnap-clear-all"
              @click="handleClearAll"
            >
              清空
            </Button>
          </div>
        </div>

        <div class="flex flex-col gap-0.5 px-2 py-1.5" role="group" aria-label="捕捉模式列表">
          <label
            v-for="mode in SNAP_MODES"
            :key="mode.id"
            class="flex items-center justify-between gap-2 px-1.5 py-1 rounded-sm cursor-pointer hover:bg-surface-hover transition-colors duration-150 ease-out"
          >
            <span class="inline-flex items-center gap-2 min-w-0">
              <span
                class="inline-flex items-center justify-center w-4 h-4 font-mono text-meta text-text-secondary shrink-0"
                aria-hidden="true"
              >
                {{ mode.symbol }}
              </span>
              <span class="text-control text-foreground truncate">{{ mode.label }}</span>
            </span>
            <Switch
              :model-value="isModeEnabled(mode.bit)"
              :aria-label="mode.label"
              :data-testid="`osnap-mode-${mode.id}`"
              @update:model-value="toggleMode(mode.bit, $event)"
            />
          </label>
        </div>

        <div class="flex flex-col gap-1.5 px-3 py-2 border-t border-border">
          <div class="flex items-center justify-between gap-2">
            <span class="text-meta text-text-secondary">靶框捕捉半径</span>
            <span
              class="font-mono text-meta text-foreground tabular-nums"
              data-testid="osnap-aperture-readout"
            >
              {{ aperturePx }} px
            </span>
          </div>
          <Slider
            :model-value="aperturePx"
            :min="6"
            :max="24"
            :step="1"
            :decimals="0"
            class="w-full"
            aria-label="靶框捕捉半径"
            data-testid="osnap-aperture-slider"
            @update:model-value="emit('update:aperturePx', $event)"
          />
          <div class="flex items-center justify-between gap-2 pt-0.5">
            <span class="text-meta text-text-secondary">Alt+点击画布设定垂足参考点</span>
            <Button
              v-if="hasBasePoint"
              variant="subtle"
              size="sm"
              class="min-h-6 px-1.5 py-0 text-meta shrink-0"
              data-testid="btn-osnap-clear-base"
              @click="emit('clear-base-point')"
            >
              清除
            </Button>
          </div>
        </div>
      </div>
    </Popover>
  </div>
</template>
