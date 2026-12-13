<script setup lang="ts">
import type { SnapKindName, WorldCoords } from '@xcad/sdk';
import { computed, ref, watch } from 'vue';
import { SNAP_MODE_DESCRIPTORS } from '../snap-overlay';
import SnapControlCapsule from './SnapControlCapsule.vue';
import SnapReticleIcon from './SnapReticleIcon.vue';
import { ToolbarSeparator } from './ui/toolbar';

const props = withDefaults(
  defineProps<{
    coordText: string;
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
      class="pointer-events-auto inline-flex items-center gap-2.5 min-w-0 min-h-[38px] overflow-hidden px-3 py-1.5 bg-surface backdrop-blur-md border border-border rounded-md shadow-capsule max-[640px]:min-h-[34px] max-[640px]:gap-2 max-[640px]:px-2.5 max-[640px]:py-1"
      data-testid="status-capsule"
    >
      <span
        class="font-mono text-meta text-foreground whitespace-nowrap tabular-nums min-w-0 truncate min-[640px]:min-w-[14ch] min-[960px]:min-w-[23ch] min-[1180px]:min-w-[25ch]"
        data-testid="coord-readout"
      >
        {{ coordText }}
      </span>
      <span
        v-if="spaceBadge"
        class="font-mono text-meta text-text-secondary whitespace-nowrap shrink-0 max-[640px]:hidden"
        data-testid="measure-space-badge"
      >
        {{ spaceBadge }}
      </span>
      <span
        class="hidden min-[480px]:max-[900px]:inline-flex items-center justify-center w-3.5 h-3.5 shrink-0"
        data-testid="snap-kind-mobile-slot"
      >
        <SnapReticleIcon
          v-if="activeSnapKind"
          :kind="activeSnapKind"
          class="w-3.5 h-3.5 text-focus-accent shrink-0"
          data-testid="snap-kind-mobile-icon"
        />
      </span>
      <span
        class="inline-flex items-center justify-center gap-1 min-w-[54px] shrink-0 max-[900px]:hidden"
        data-testid="snap-kind-slot"
      >
        <template v-if="activeSnapLabel">
          <SnapReticleIcon
            v-if="activeSnapKind"
            :kind="activeSnapKind"
            class="w-3 h-3 text-focus-accent shrink-0"
          />
          <span
            class="font-mono text-meta text-focus-accent whitespace-nowrap"
            data-testid="snap-kind-badge"
          >
            {{ activeSnapLabel }}
          </span>
        </template>
      </span>
      <ToolbarSeparator class="shrink-0" />
      <span
        class="font-mono text-meta text-foreground whitespace-nowrap tabular-nums shrink-0 min-w-[4.5ch] text-right"
        data-testid="zoom-readout"
      >
        {{ Math.round(zoomPercent) }}%
      </span>
      <template v-if="layoutName">
        <ToolbarSeparator class="max-[1024px]:hidden" />
        <span
          class="font-mono text-meta text-foreground whitespace-nowrap max-[1024px]:hidden"
          data-testid="layout-readout"
        >
          {{ layoutName }}
        </span>
        <ToolbarSeparator :class="spaceBadge ? 'max-[1400px]:hidden' : 'max-[1180px]:hidden'" />
        <span
          class="font-mono text-meta text-foreground whitespace-nowrap tabular-nums"
          :class="spaceBadge ? 'max-[1400px]:hidden' : 'max-[1180px]:hidden'"
          data-testid="prim-readout"
        >
          {{ primitiveCount }} 图元
        </span>
      </template>
      <template v-if="(props.tileTotal ?? 0) > 0 || props.layoutName">
        <ToolbarSeparator
          :class="
            spaceBadge
              ? 'max-[1400px]:hidden'
              : (props.tileTotal ?? 0) === 0 || (props.tileMounted ?? 0) >= (props.tileTotal ?? 0)
                ? 'max-[1180px]:hidden'
                : ''
          "
        />
        <span
          class="font-mono text-meta text-foreground whitespace-nowrap tabular-nums"
          :class="
            spaceBadge
              ? 'max-[1400px]:hidden'
              : (props.tileTotal ?? 0) === 0 || (props.tileMounted ?? 0) >= (props.tileTotal ?? 0)
                ? 'max-[1180px]:hidden'
                : ''
          "
          data-testid="tile-progress-readout"
        >
          {{ (props.tileTotal ?? 0) > 0 ? `瓦片 ${props.tileMounted ?? 0}/${props.tileTotal ?? 0}` : '瓦片 0' }}
        </span>
      </template>
      <span
        v-if="isLoading"
        class="text-meta text-text-secondary whitespace-nowrap"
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
