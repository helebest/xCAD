<script setup lang="ts">
import { RiArrowUpSLine, RiCloseLine, RiCrosshair2Line } from '@remixicon/vue';
import type { WorldCoords } from '@xcad/sdk';
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue';
import { SNAP_MODE_DESCRIPTORS } from '../snap-overlay';
import SnapSettingsPanel from './SnapSettingsPanel.vue';
import { Button, IconButton } from './ui/button';
import { Popover } from './ui/popover';
import { ToolbarSeparator } from './ui/toolbar';

const props = withDefaults(
  defineProps<{
    enabled: boolean;
    mask: number;
    aperturePx: number;
    showTooltip?: boolean;
    hasBasePoint?: boolean;
    basePoint?: WorldCoords | null;
    basePointText?: string | null;
    hasActiveDrawing?: boolean;
    pickingActive?: boolean;
    hasRightPanelOpen?: boolean;
    preSoloMask?: number | null | undefined;
    open?: boolean | null;
  }>(),
  {
    showTooltip: true,
    hasBasePoint: false,
    basePoint: null,
    basePointText: null,
    hasActiveDrawing: true,
    pickingActive: true,
    hasRightPanelOpen: false,
    preSoloMask: undefined,
    open: null,
  },
);

const emit = defineEmits<{
  'update:enabled': [value: boolean];
  'update:mask': [value: number];
  'update:aperturePx': [value: number];
  'update:showTooltip': [value: boolean];
  'update:preSoloMask': [value: number | null];
  'update:open': [value: boolean];
  'escape-close': [];
  'clear-base-point': [];
}>();

const capsuleHostRef = ref<HTMLElement | null>(null);
const popoverRootRef = ref<HTMLElement | null>(null);
const internalOpen = ref(false);
const internalPreSoloMask = ref<number | null>(null);
const preClearMask = ref<number | null>(null);
const preClearSoloMask = ref<number | null>(null);
const viewportWidth = ref<number>(typeof window !== 'undefined' ? window.innerWidth : 1280);

const effectivePreSoloMask = computed<number | null>({
  get: () => (props.preSoloMask !== undefined ? props.preSoloMask : internalPreSoloMask.value),
  set: (val: number | null) => {
    internalPreSoloMask.value = val;
    emit('update:preSoloMask', val);
  },
});

watch(
  () => props.mask,
  (nextMask) => {
    // Clear persisted solo state if mask changes externally to 0 or multi-bit mask
    if (effectivePreSoloMask.value !== null && (nextMask === 0 || (nextMask & (nextMask - 1)) !== 0)) {
      effectivePreSoloMask.value = null;
    }
  },
);

function handleWindowResize(): void {
  if (typeof window !== 'undefined') {
    viewportWidth.value = window.innerWidth;
  }
}

onMounted(() => {
  handleWindowResize();
  window.addEventListener('resize', handleWindowResize, { passive: true });
});

onUnmounted(() => {
  window.removeEventListener('resize', handleWindowResize);
});

const popoverOpen = computed<boolean>({
  get: () => (props.open !== null ? props.open : internalOpen.value),
  set: (val: boolean) => {
    internalOpen.value = val;
    emit('update:open', val);
  },
});

const activeModeCount = computed(() =>
  SNAP_MODE_DESCRIPTORS.reduce((acc, mode) => acc + ((props.mask & mode.bit) !== 0 ? 1 : 0), 0),
);

const isStandby = computed(() => !props.hasActiveDrawing);
const hasSelectedModes = computed(() => activeModeCount.value > 0);
const isEmptyMask = computed(() => props.enabled && !hasSelectedModes.value);
const isArmedCalm = computed(
  () => props.hasActiveDrawing && props.enabled && hasSelectedModes.value && !props.pickingActive,
);
const showAmberActive = computed(
  () => props.hasActiveDrawing && props.enabled && hasSelectedModes.value && props.pickingActive,
);

const soloModeLabel = computed<string | null>(() => {
  if (effectivePreSoloMask.value === null || activeModeCount.value !== 1) return null;
  return SNAP_MODE_DESCRIPTORS.find((m) => (props.mask & m.bit) !== 0)?.label ?? null;
});

const fullStatusText = computed(() => {
  if (!props.enabled) return '已关闭';
  if (!hasSelectedModes.value) return '未选模式';
  if (isStandby.value) return soloModeLabel.value ? `待机 · 仅·${soloModeLabel.value}` : '待机';
  if (isArmedCalm.value) {
    return soloModeLabel.value
      ? `就绪 · 仅·${soloModeLabel.value}`
      : `已就绪 ${activeModeCount.value} 项`;
  }
  if (soloModeLabel.value) return `仅·${soloModeLabel.value}`;
  return `已开启 ${activeModeCount.value} 项`;
});

const compactStatusText = computed(() => {
  if (!props.enabled) return '关';
  if (!hasSelectedModes.value) return '0/7';
  if (isStandby.value) return '待机';
  if (soloModeLabel.value) return `仅·${soloModeLabel.value}`;
  if (isArmedCalm.value) return `就绪 ${activeModeCount.value}/7`;
  return `${activeModeCount.value}/7`;
});

const popoverCollisionPadding = computed(() => {
  if (isStandby.value && viewportWidth.value >= 1200) {
    if (props.hasRightPanelOpen) {
      // Dock left of centered onboarding card so it clears both empty-prompt and open right inspector
      return {
        top: 68,
        bottom: 12,
        left: 88,
        right: Math.ceil(viewportWidth.value / 2 + 215),
      };
    }
    // Dock right of centered onboarding card (max-w ~440px) while remaining horizontally anchored over the trigger
    return {
      top: 68,
      bottom: 12,
      left: Math.ceil(viewportWidth.value / 2 + 215),
      right: 12,
    };
  }
  if (props.hasRightPanelOpen && viewportWidth.value >= 776) {
    return { top: 68, bottom: 12, left: 76, right: 368 };
  }
  return { top: 68, bottom: 12, left: 76, right: 12 };
});

const desktopIgnoreOutsideSelector = computed<string | undefined>(() =>
  viewportWidth.value >= 776
    ? '[data-testid="cad-canvas"], [data-testid="snap-reticle-canvas"], [data-testid="measure-tool-subpanel"], [data-testid="measure-ledger-panel"], [data-testid="measure-arc-bottom-bar"], [data-testid="markup-tool-subpanel"], [data-testid="markup-list-panel"], [data-testid="markup-context-bottom-bar"], [data-testid="stamp-picker-popover"], [data-testid="snap-control-capsule"]'
    : undefined,
);

function focusSettingsTrigger(): void {
  void nextTick(() => {
    const trigger = capsuleHostRef.value?.querySelector(
      '[data-testid="btn-osnap-settings"]',
    ) as HTMLElement | null;
    trigger?.focus();
  });
}

function handleEscapeClose(): void {
  focusSettingsTrigger();
  emit('escape-close');
}

function handleCloseFromPanel(): void {
  popoverOpen.value = false;
  focusSettingsTrigger();
}

watch(
  [popoverOpen, popoverRootRef],
  ([isOpen, root]) => {
    if (!isOpen || !root) return;
    void nextTick(() => {
      const currentRoot = popoverRootRef.value;
      if (!currentRoot || !popoverOpen.value) return;
      const firstControl =
        (currentRoot.querySelector('[data-testid="snap-master-switch"]') as HTMLElement | null) ??
        (currentRoot.querySelector('input:not([disabled]), button:not([disabled])') as HTMLElement | null);
      firstControl?.focus();
    });
  },
  { flush: 'post' },
);
</script>

<template>
  <div ref="capsuleHostRef" class="pointer-events-auto shrink-0 inline-flex items-center">
    <div
      class="inline-flex items-center gap-0.5 p-1 bg-surface backdrop-blur-md border border-border rounded-md shadow-capsule max-[640px]:p-0.5"
      data-testid="snap-control-capsule"
    >
      <Button
        :variant="isStandby || isEmptyMask || isArmedCalm ? 'subtle' : 'ghost'"
        :active-tone="showAmberActive ? 'focus' : 'accent'"
        size="md"
        :pressed="enabled"
        :data-standby="isStandby ? 'true' : undefined"
        :data-armed-calm="isArmedCalm ? 'true' : undefined"
        :data-empty-mask="isEmptyMask ? 'true' : undefined"
        :aria-label="`对象捕捉 (F3)：${fullStatusText}`"
        :title="
          isArmedCalm
            ? '对象捕捉已就绪（进入测量/批注或按住 Alt 时自动吸附，F3 切换）'
            : undefined
        "
        class="min-h-7 max-[640px]:min-h-9 [@media(pointer:coarse)]:min-h-10 px-2 py-0.5 gap-1.5"
        data-testid="btn-osnap-toggle"
        @click="emit('update:enabled', !enabled)"
      >
        <RiCrosshair2Line class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
        <span
          v-if="isEmptyMask"
          class="w-1.5 h-1.5 rounded-sm bg-status-warning shrink-0"
          aria-hidden="true"
          data-testid="osnap-empty-warning-dot"
        />
        <span
          v-else-if="isArmedCalm"
          class="w-1.5 h-1.5 rounded-sm bg-focus-accent shrink-0"
          aria-hidden="true"
          data-testid="osnap-armed-dot"
        />
        <span class="max-[819px]:hidden">捕捉</span>
        <span
          class="font-mono text-meta tabular-nums max-[1025px]:hidden min-[1025px]:min-w-[8.5ch] text-center"
          :class="showAmberActive ? 'text-focus-accent' : 'text-text-secondary'"
          data-testid="osnap-status-text"
        >
          {{ fullStatusText }}
        </span>
        <span
          class="hidden max-[1025px]:inline font-mono text-meta tabular-nums"
          :class="showAmberActive ? 'text-focus-accent' : 'text-text-secondary'"
          data-testid="osnap-status-compact"
        >
          {{ compactStatusText }}
        </span>
        <span
          class="font-mono text-meta tabular-nums"
          :class="showAmberActive ? 'text-focus-accent' : 'text-text-secondary'"
        >
          F3
        </span>
      </Button>

      <template v-if="hasBasePoint">
        <ToolbarSeparator class="h-[14px]" />
        <Button
          variant="subtle"
          size="sm"
          class="min-h-7 px-1.5 py-0.5 gap-1 font-mono text-meta max-[640px]:px-1 max-[640px]:gap-0.5"
          :class="showAmberActive ? 'text-focus-accent' : 'text-text-secondary'"
          aria-label="清除垂足参考基准点"
          title="点击清除已设定的垂足参考基准点"
          data-testid="btn-osnap-clear-base-pill"
          @click="emit('clear-base-point')"
        >
          <span class="max-[640px]:hidden">基准</span>
          <span class="hidden max-[640px]:inline">基</span>
          <RiCloseLine class="w-3.5 h-3.5 shrink-0" aria-hidden="true" />
        </Button>
      </template>

      <ToolbarSeparator
        class="h-[14px] transition-opacity duration-100 ease-out motion-reduce:transition-none"
        :class="showAmberActive && !hasBasePoint ? 'opacity-0' : ''"
      />

      <Popover
        v-model:open="popoverOpen"
        side="top"
        align="end"
        :side-offset="8"
        :collision-padding="popoverCollisionPadding"
        sticky="always"
        :portal-to="capsuleHostRef"
        aria-labelledby="snap-settings-title"
        :prevent-open-auto-focus="true"
        :ignore-outside-selector="desktopIgnoreOutsideSelector"
        content-class="w-[300px] max-w-[calc(100vw-88px)] p-0 rounded-md overflow-hidden"
        @escape-close="handleEscapeClose"
      >
        <template #trigger>
          <IconButton
            label="捕捉模式设置 (Shift+F3)"
            aria-keyshortcuts="Shift+F3"
            :aria-expanded="popoverOpen ? 'true' : 'false'"
            aria-controls="osnap-popover"
            aria-haspopup="dialog"
            class="min-w-7 min-h-7 max-[640px]:min-w-9 max-[640px]:min-h-9 [@media(pointer:coarse)]:min-w-10 [@media(pointer:coarse)]:min-h-10"
            data-testid="btn-osnap-settings"
          >
            <RiArrowUpSLine
              class="w-[15px] h-[15px] shrink-0 transition-transform duration-150 ease-out motion-reduce:transition-none"
              :class="popoverOpen ? 'rotate-180' : ''"
              aria-hidden="true"
            />
          </IconButton>
        </template>

        <div id="osnap-popover" ref="popoverRootRef" class="flex flex-col" data-testid="osnap-popover">
          <SnapSettingsPanel
            embedded
            :standby="isStandby"
            :picking-active="Boolean(pickingActive)"
            :open="popoverOpen"
            :enabled="enabled"
            :mask="mask"
            :aperture-px="aperturePx"
            :show-tooltip="Boolean(showTooltip)"
            :has-base-point="Boolean(hasBasePoint)"
            :base-point="basePoint ?? null"
            :base-point-text="basePointText ?? null"
            :pre-solo-mask="effectivePreSoloMask"
            :pre-clear-mask="preClearMask"
            :pre-clear-solo-mask="preClearSoloMask"
            @close="handleCloseFromPanel"
            @update:enabled="emit('update:enabled', $event)"
            @update:mask="emit('update:mask', $event)"
            @update:aperture-px="emit('update:aperturePx', $event)"
            @update:show-tooltip="emit('update:showTooltip', $event)"
            @update:pre-solo-mask="effectivePreSoloMask = $event"
            @update:pre-clear-mask="preClearMask = $event"
            @update:pre-clear-solo-mask="preClearSoloMask = $event"
            @clear-base-point="emit('clear-base-point')"
          />
        </div>
      </Popover>
    </div>
  </div>
</template>
