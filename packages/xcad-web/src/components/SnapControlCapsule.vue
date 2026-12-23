<script setup lang="ts">
import { RiArrowUpSLine, RiCloseLine, RiCrosshair2Line } from '@remixicon/vue';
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
    hasBasePoint?: boolean;
    basePointText?: string | null;
    hasActiveDrawing?: boolean;
    pickingActive?: boolean;
    hasRightPanelOpen?: boolean;
    open?: boolean | null;
  }>(),
  {
    hasBasePoint: false,
    basePointText: null,
    hasActiveDrawing: true,
    pickingActive: true,
    hasRightPanelOpen: false,
    open: null,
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

const capsuleHostRef = ref<HTMLElement | null>(null);
const popoverRootRef = ref<HTMLElement | null>(null);
const internalOpen = ref(false);
const viewportWidth = ref<number>(typeof window !== 'undefined' ? window.innerWidth : 1280);
const topbarOffsetPx = ref<number>(60);

function readTopbarOffsetPx(): number {
  if (typeof window === 'undefined' || typeof document === 'undefined') return 60;
  const raw = window
    .getComputedStyle(document.documentElement)
    .getPropertyValue('--xcad-topbar-offset')
    .trim();
  const parsed = Number.parseFloat(raw);
  return Number.isFinite(parsed) && parsed > 0 ? Math.ceil(parsed) : 60;
}

function handleWindowResize(): void {
  if (typeof window !== 'undefined') {
    viewportWidth.value = window.innerWidth;
    topbarOffsetPx.value = readTopbarOffsetPx();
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

const fullStatusText = computed(() => {
  if (!props.enabled) return '已关闭';
  if (!hasSelectedModes.value) return '未选模式';
  if (isStandby.value) return '待机';
  if (isArmedCalm.value) return `已就绪 ${activeModeCount.value} 项`;
  return `已开启 ${activeModeCount.value} 项`;
});

const popoverCollisionPadding = computed(() => {
  const top = Math.max(68, topbarOffsetPx.value + 8);
  if (isStandby.value && viewportWidth.value >= 1200) {
    if (props.hasRightPanelOpen) {
      return {
        top,
        bottom: 12,
        left: 88,
        right: Math.ceil(viewportWidth.value / 2 + 215),
      };
    }
    return {
      top,
      bottom: 12,
      left: Math.ceil(viewportWidth.value / 2 + 215),
      right: 12,
    };
  }
  if (props.hasRightPanelOpen && viewportWidth.value >= 776) {
    return { top, bottom: 12, left: 76, right: 368 };
  }
  return { top, bottom: 12, left: 76, right: 12 };
});

const desktopIgnoreOutsideSelector = computed<string | undefined>(() =>
  viewportWidth.value >= 776
    ? '[data-testid="cad-canvas"], [data-testid="snap-reticle-canvas"], [data-testid="measure-tool-subpanel"], [data-testid="measure-ledger-panel"], [data-testid="measure-arc-bottom-bar"], [data-testid="markup-tool-subpanel"], [data-testid="markup-list-panel"], [data-testid="stamp-picker-popover"], [data-testid="snap-control-capsule"]'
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

watch(popoverOpen, (isOpen) => {
  if (isOpen) {
    topbarOffsetPx.value = readTopbarOffsetPx();
  }
});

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
          class="w-[7px] h-[7px] rounded-[2px] border-[1.5px] border-status-warning bg-transparent shrink-0"
          aria-hidden="true"
          data-testid="osnap-empty-warning-dot"
        />
        <span
          v-else-if="isArmedCalm"
          class="w-1.5 h-1.5 rounded-sm bg-focus-accent shrink-0"
          aria-hidden="true"
          data-testid="osnap-armed-dot"
        />
        <span>捕捉</span>
      </Button>

      <template v-if="hasBasePoint">
        <ToolbarSeparator class="h-[14px]" />
        <Button
          variant="subtle"
          size="sm"
          class="min-h-7 px-1.5 py-0.5 gap-1 font-sans text-meta tabular-nums max-[640px]:px-1 max-[640px]:gap-0.5"
          :class="showAmberActive ? 'text-focus-accent' : 'text-text-secondary'"
          aria-label="清除垂足参考基准点"
          :title="
            basePointText ? `清除垂足参考基准点 ${basePointText}` : '点击清除已设定的垂足参考基准点'
          "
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
        content-class="w-[300px] max-w-[calc(100vw-88px)] p-0 rounded-lg overflow-hidden"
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
            @close="handleCloseFromPanel"
            @update:enabled="emit('update:enabled', $event)"
            @update:mask="emit('update:mask', $event)"
            @update:aperture-px="emit('update:aperturePx', $event)"
          />
        </div>
      </Popover>
    </div>
  </div>
</template>
