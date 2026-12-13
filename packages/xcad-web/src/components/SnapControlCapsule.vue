<script setup lang="ts">
import { RiArrowUpSLine, RiCrosshair2Line } from '@remixicon/vue';
import { computed, nextTick, ref, watch } from 'vue';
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
    hasActiveDrawing?: boolean;
    open?: boolean | null;
  }>(),
  {
    showTooltip: true,
    hasBasePoint: false,
    hasActiveDrawing: true,
    open: null,
  },
);

const emit = defineEmits<{
  'update:enabled': [value: boolean];
  'update:mask': [value: number];
  'update:aperturePx': [value: number];
  'update:showTooltip': [value: boolean];
  'update:open': [value: boolean];
  'escape-close': [];
  'clear-base-point': [];
}>();

const capsuleRef = ref<HTMLElement | null>(null);
const popoverRootRef = ref<HTMLElement | null>(null);
const internalOpen = ref(false);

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
const showAmberActive = computed(() => props.hasActiveDrawing && props.enabled);

const fullStatusText = computed(() => {
  if (isStandby.value) return '待机';
  return props.enabled ? `已开启 ${activeModeCount.value} 项` : '已关闭';
});

const compactStatusText = computed(() => {
  if (isStandby.value) return '待机';
  return props.enabled ? `${activeModeCount.value}/7` : '关';
});

function focusSettingsTrigger(): void {
  void nextTick(() => {
    const trigger = capsuleRef.value?.querySelector(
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
  if (!isOpen) return;
  void nextTick(() => {
    const root = popoverRootRef.value;
    if (!root) return;
    if (document.activeElement && root.contains(document.activeElement)) return;
    const firstControl =
      (root.querySelector('[data-testid="snap-master-switch"]') as HTMLElement | null) ??
      (root.querySelector('input:not([disabled]), button:not([disabled])') as HTMLElement | null);
    firstControl?.focus();
  });
});
</script>

<template>
  <div
    ref="capsuleRef"
    class="pointer-events-auto shrink-0 inline-flex items-center gap-0.5 p-1 bg-surface backdrop-blur-md border border-border rounded-md shadow-capsule max-[640px]:p-0.5"
    data-testid="snap-control-capsule"
  >
    <Button
      :variant="isStandby ? 'subtle' : 'ghost'"
      :active-tone="isStandby ? 'accent' : 'focus'"
      size="md"
      :pressed="enabled"
      :data-standby="isStandby ? 'true' : undefined"
      aria-label="对象捕捉 (F3)"
      class="min-h-7 px-2 py-0.5 gap-1.5"
      data-testid="btn-osnap-toggle"
      @click="emit('update:enabled', !enabled)"
    >
      <RiCrosshair2Line class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
      <span class="max-[640px]:hidden">捕捉</span>
      <span
        class="font-mono text-meta tabular-nums max-[1025px]:hidden"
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

    <ToolbarSeparator class="h-[14px]" />

    <Popover
      v-model:open="popoverOpen"
      side="top"
      align="end"
      :side-offset="8"
      content-class="w-[300px] max-w-[calc(100vw-24px)] p-0 overflow-hidden"
      @escape-close="handleEscapeClose"
    >
      <template #trigger>
        <IconButton
          label="捕捉模式设置"
          :aria-expanded="popoverOpen ? 'true' : 'false'"
          aria-controls="osnap-popover"
          aria-haspopup="dialog"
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

      <div id="osnap-popover" ref="popoverRootRef" class="flex flex-col" data-testid="osnap-popover">
        <SnapSettingsPanel
          embedded
          :standby="isStandby"
          :open="popoverOpen"
          :enabled="enabled"
          :mask="mask"
          :aperture-px="aperturePx"
          :show-tooltip="Boolean(showTooltip)"
          :has-base-point="Boolean(hasBasePoint)"
          @close="handleCloseFromPanel"
          @update:enabled="emit('update:enabled', $event)"
          @update:mask="emit('update:mask', $event)"
          @update:aperture-px="emit('update:aperturePx', $event)"
          @update:show-tooltip="emit('update:showTooltip', $event)"
          @clear-base-point="emit('clear-base-point')"
        />
      </div>
    </Popover>
  </div>
</template>
