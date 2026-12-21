<script setup lang="ts">
import type { SnapKindName, WorldCoords } from '@xcad/sdk';
import { computed, ref, watch } from 'vue';
import { SNAP_MODE_DESCRIPTORS } from '../snap-overlay';
import MiddleEllipsisText from './MiddleEllipsisText.vue';
import SnapControlCapsule from './SnapControlCapsule.vue';
import { ToolbarSeparator } from './ui/toolbar';

const props = withDefaults(
  defineProps<{
    coordText?: string;
    coordXText?: string | null;
    coordYText?: string | null;
    coordUnit?: string | null;
    spaceBadge?: string | null;
    activeSnapLabel?: string | null;
    activeSnapKind?: SnapKindName | null;
    zoomPercent: number;
    layoutName?: string | null;
    primitiveCount?: number;
    tileMounted?: number;
    tileTotal?: number;
    isLoading?: boolean;
    snapEnabled: boolean;
    snapMask: number;
    snapAperturePx: number;
    snapShowTooltip?: boolean;
    hasSnapBasePoint?: boolean;
    snapBasePoint?: WorldCoords | null;
    snapBasePointText?: string | null;
    hasActiveDrawing?: boolean;
    minimapVisible?: boolean;
    snapPickingActive?: boolean;
    hasRightPanelOpen?: boolean;
    snapPreSoloMask?: number | null | undefined;
    snapSettingsOpen?: boolean | null;
  }>(),
  {
    coordText: 'X -- · Y --',
    coordXText: null,
    coordYText: null,
    coordUnit: null,
    spaceBadge: null,
    activeSnapLabel: null,
    activeSnapKind: null,
    layoutName: null,
    primitiveCount: 0,
    tileMounted: 0,
    tileTotal: 0,
    isLoading: false,
    snapShowTooltip: true,
    hasSnapBasePoint: false,
    snapBasePoint: null,
    snapBasePointText: null,
    hasActiveDrawing: true,
    minimapVisible: false,
    snapPickingActive: true,
    hasRightPanelOpen: false,
    snapPreSoloMask: undefined,
    snapSettingsOpen: null,
  },
);

const emit = defineEmits<{
  'toggle-snap': [enabled: boolean];
  'open-snap-settings': [];
  'update:snapSettingsOpen': [open: boolean];
  'snap-escape-close': [];
  'update:snapMask': [mask: number];
  'update:snapAperturePx': [aperturePx: number];
  'update:snapShowTooltip': [showTooltip: boolean];
  'update:snapPreSoloMask': [mask: number | null];
  'clear-snap-base-point': [];
}>();

const internalSnapOpen = ref<boolean>(false);
const isSnapPopoverOpen = computed<boolean>(() =>
  props.snapSettingsOpen !== null ? props.snapSettingsOpen : internalSnapOpen.value,
);

const coordXTitle = computed<string>(() =>
  props.coordUnit && parsedCoord.value.x !== '--'
    ? `${parsedCoord.value.x} ${props.coordUnit}`
    : parsedCoord.value.x,
);

const coordYTitle = computed<string>(() =>
  props.coordUnit && parsedCoord.value.y !== '--'
    ? `${parsedCoord.value.y} ${props.coordUnit}`
    : parsedCoord.value.y,
);

const parsedCoord = computed<{ x: string; y: string }>(() => {
  if (props.coordXText !== null && props.coordYText !== null) {
    return {
      x: props.coordXText,
      y: props.coordYText,
    };
  }
  const m = props.coordText.match(/X\s*(\S+)\s*·\s*Y\s*(\S+)/);
  if (m) {
    return {
      x: m[1] ?? '--',
      y: m[2] ?? '--',
    };
  }
  return { x: '--', y: '--' };
});

const tileDisplayText = computed<string>(() =>
  (props.tileTotal ?? 0) > 0 ? `${props.tileMounted ?? 0}/${props.tileTotal ?? 0}` : '0',
);

const zoomFullTitleText = computed<string>(() => {
  const rounded = Number.isFinite(props.zoomPercent) ? Math.max(0, Math.round(props.zoomPercent)) : 100;
  return `${rounded}%`;
});

const zoomDisplayText = computed<string>(() => {
  const rounded = Number.isFinite(props.zoomPercent) ? Math.max(0, Math.round(props.zoomPercent)) : 100;
  if (rounded < 10_000) return `${rounded}%`;
  let exp = Math.floor(Math.log10(rounded));
  let fixed = (rounded / 10 ** exp).toFixed(2);
  if (Number(fixed) >= 10) {
    exp += 1;
    fixed = '1.00';
  }
  return `${fixed}e${exp}%`;
});

const primVisibilityClass = 'max-[1220px]:hidden';
const tileVisibilityClass = 'max-[1380px]:hidden';

const snapLiveAnnouncement = ref<string>('');
watch(
  [() => props.snapEnabled, () => props.snapMask, () => props.hasSnapBasePoint],
  ([enabled, mask, hasBase], [prevEnabled, prevMask, prevHasBase]) => {
    if (enabled !== prevEnabled || mask !== prevMask) {
      const count = SNAP_MODE_DESCRIPTORS.reduce(
        (acc, m) => acc + ((mask & m.bit) !== 0 ? 1 : 0),
        0,
      );
      if (!enabled) {
        snapLiveAnnouncement.value = '对象捕捉已关闭';
      } else if (count === 0) {
        snapLiveAnnouncement.value = '对象捕捉已开启，当前未选择捕捉模式';
      } else {
        snapLiveAnnouncement.value = `对象捕捉已开启，已选 ${count} 项模式`;
      }
      return;
    }
    if (hasBase !== prevHasBase) {
      snapLiveAnnouncement.value = hasBase ? '已设定垂足参考基准点' : '已清除垂足参考基准点';
    }
  },
);

function handleSnapOpenChange(nextOpen: boolean): void {
  internalSnapOpen.value = nextOpen;
  emit('update:snapSettingsOpen', nextOpen);
  if (nextOpen) {
    emit('open-snap-settings');
  }
}
</script>

<template>
  <div
    class="fixed bottom-3 left-1/2 -translate-x-1/2 inline-flex items-center gap-2 max-w-[calc(100vw-24px)] pointer-events-none max-[640px]:bottom-2 max-[640px]:gap-1.5"
    :class="[
      isSnapPopoverOpen ? 'z-[35]' : 'z-20',
      minimapVisible ? 'min-[1280px]:max-w-[calc(100vw-432px)]' : '',
    ]"
    data-testid="bottom-status-row"
  >
    <footer
      class="pointer-events-auto inline-flex items-center gap-2.5 min-w-0 min-h-[38px] overflow-hidden px-3.5 py-1.5 font-sans text-control bg-surface backdrop-blur-md border border-border rounded-md shadow-capsule whitespace-nowrap max-[640px]:min-h-[34px] max-[640px]:gap-2 max-[640px]:px-2.5 max-[640px]:py-1 max-[480px]:gap-1.5 max-[480px]:px-2"
      data-testid="status-capsule"
    >
      <!-- Leftmost Fixed-Width Truncated Layout Slot (< 640px hidden so coords keep priority) -->
      <template v-if="layoutName">
        <span
          class="inline-flex items-center gap-1.5 shrink-0 max-[640px]:hidden"
          data-testid="layout-slot"
        >
          <span class="font-sans text-control text-text-secondary shrink-0">布局</span>
          <div class="w-[76px] xl:w-[92px] shrink-0 text-left">
            <MiddleEllipsisText
              :text="layoutName"
              :threshold="10"
              :tail-length="4"
              tooltip-side="top"
              :focusable="true"
              class="font-sans text-control text-foreground flex w-full"
              data-testid="layout-readout"
            />
          </div>
        </span>
        <ToolbarSeparator class="shrink-0 max-[640px]:hidden" />
      </template>

      <!-- Fixed-Width Right-Aligned Coordinate Slot -->
      <span class="inline-flex items-center gap-1.5 min-w-0 shrink-0">
        <span class="font-sans text-control text-text-secondary shrink-0 max-[860px]:hidden">坐标</span>
        <span
          class="inline-flex items-center gap-1 font-sans text-control text-foreground whitespace-nowrap tabular-nums min-w-0 shrink-0"
          :aria-label="coordUnit ? `坐标（单位：${coordUnit}）` : undefined"
          data-testid="coord-readout"
        >
          <span class="text-text-muted shrink-0">X</span>{{ ' ' }}<span
            class="inline-block w-[12.5ch] max-[480px]:w-auto max-[480px]:max-w-[10.5ch] shrink-0 text-right font-sans text-control text-foreground tabular-nums whitespace-nowrap overflow-hidden text-ellipsis"
            :title="coordXTitle"
            data-testid="coord-x-readout"
          >{{ parsedCoord.x }}</span>{{ ' ' }}<span class="text-text-muted shrink-0">·</span>{{ ' ' }}<span class="text-text-muted shrink-0">Y</span>{{ ' ' }}<span
            class="inline-block w-[12.5ch] max-[480px]:w-auto max-[480px]:max-w-[10.5ch] shrink-0 text-right font-sans text-control text-foreground tabular-nums whitespace-nowrap overflow-hidden text-ellipsis"
            :title="coordYTitle"
            data-testid="coord-y-readout"
          >{{ parsedCoord.y }}</span>
        </span>
      </span>

      <ToolbarSeparator class="shrink-0 max-[480px]:hidden" />

      <!-- Fixed-Width Right-Aligned Zoom Scale Slot (< 480px hidden so X/Y never clips on mobile) -->
      <span class="inline-flex items-center gap-1.5 shrink-0 max-[480px]:hidden">
        <span class="font-sans text-control text-text-secondary shrink-0 max-[960px]:hidden">缩放比例</span>
        <span
          class="inline-block w-[8.5ch] text-right font-sans text-control text-foreground whitespace-nowrap tabular-nums overflow-hidden text-ellipsis shrink-0"
          :title="zoomFullTitleText"
          data-testid="zoom-readout"
        >
          {{ zoomDisplayText }}
        </span>
      </span>

      <!-- Fixed-Width Right-Aligned Primitive Count Slot (< 1220px hidden) -->
      <template v-if="layoutName">
        <ToolbarSeparator class="shrink-0" :class="primVisibilityClass" />
        <span class="inline-flex items-center gap-1.5 shrink-0" :class="primVisibilityClass">
          <span class="font-sans text-control text-text-secondary shrink-0">图元数量</span>
          <span
            class="inline-block w-[9.5ch] text-right font-sans text-control text-foreground whitespace-nowrap tabular-nums overflow-hidden text-ellipsis shrink-0"
            :title="(props.primitiveCount ?? 0).toLocaleString('en-US')"
            data-testid="prim-readout"
          >
            {{ (props.primitiveCount ?? 0).toLocaleString('en-US') }}
          </span>
        </span>
      </template>

      <!-- Fixed-Width Right-Aligned Tile Count Slot (< 1380px hidden, stable breakpoint during streaming) -->
      <template v-if="(props.tileTotal ?? 0) > 0 || props.layoutName">
        <ToolbarSeparator class="shrink-0" :class="tileVisibilityClass" />
        <span class="inline-flex items-center gap-1.5 shrink-0" :class="tileVisibilityClass">
          <span class="font-sans text-control text-text-secondary shrink-0">瓦片数量</span>
          <span
            class="inline-block w-[7ch] text-right font-sans text-control text-foreground whitespace-nowrap tabular-nums overflow-hidden text-ellipsis shrink-0"
            :title="tileDisplayText"
            data-testid="tile-progress-readout"
          >
            {{ tileDisplayText }}
          </span>
        </span>
      </template>

      <span
        v-if="isLoading"
        class="font-sans text-control text-text-secondary whitespace-nowrap shrink-0"
        data-testid="loading-indicator"
      >
        加载中...
      </span>
    </footer>

    <SnapControlCapsule
      :enabled="props.snapEnabled"
      :mask="props.snapMask"
      :aperture-px="props.snapAperturePx"
      :show-tooltip="Boolean(props.snapShowTooltip)"
      :has-base-point="Boolean(props.hasSnapBasePoint)"
      :base-point="props.snapBasePoint ?? null"
      :base-point-text="props.snapBasePointText ?? null"
      :has-active-drawing="Boolean(props.hasActiveDrawing)"
      :picking-active="Boolean(props.snapPickingActive)"
      :has-right-panel-open="Boolean(props.hasRightPanelOpen)"
      :pre-solo-mask="props.snapPreSoloMask"
      :open="props.snapSettingsOpen"
      @update:enabled="emit('toggle-snap', $event)"
      @update:open="handleSnapOpenChange"
      @escape-close="emit('snap-escape-close')"
      @update:mask="emit('update:snapMask', $event)"
      @update:aperture-px="emit('update:snapAperturePx', $event)"
      @update:show-tooltip="emit('update:snapShowTooltip', $event)"
      @update:pre-solo-mask="emit('update:snapPreSoloMask', $event)"
      @clear-base-point="emit('clear-snap-base-point')"
    />
    <span
      class="visually-hidden"
      role="status"
      aria-live="polite"
      data-testid="osnap-live-announcer"
    >
      {{ snapLiveAnnouncement }}
    </span>
  </div>
</template>
