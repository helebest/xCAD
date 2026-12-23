<script setup lang="ts">
import { RiCheckLine, RiCloseLine, RiCrosshair2Line } from '@remixicon/vue';
import { SNAP_MASK_ALL, type SnapKindName } from '@xcad/sdk';
import { computed, nextTick, ref } from 'vue';
import { SNAP_MODE_DESCRIPTORS, type SnapModeDescriptor } from '../snap-overlay';
import SnapReticleIcon from './SnapReticleIcon.vue';
import { Button, IconButton } from './ui/button';
import { FloatingPanel } from './ui/floating-panel';
import { ScrollArea } from './ui/scroll-area';
import { Slider } from './ui/slider';
import { Switch } from './ui/switch';

const TWO_COL_DOWN_MAP: Record<SnapKindName, SnapKindName> = {
  endpoint: 'intersection',
  midpoint: 'perpendicular',
  intersection: 'center',
  perpendicular: 'quadrant',
  center: 'nearest',
  quadrant: 'nearest',
  nearest: 'endpoint',
};

const TWO_COL_UP_MAP: Record<SnapKindName, SnapKindName> = {
  endpoint: 'nearest',
  midpoint: 'quadrant',
  intersection: 'endpoint',
  perpendicular: 'midpoint',
  center: 'intersection',
  quadrant: 'perpendicular',
  nearest: 'center',
};

const props = withDefaults(
  defineProps<{
    open: boolean;
    embedded?: boolean;
    standby?: boolean;
    pickingActive?: boolean;
    enabled: boolean;
    mask: number;
    aperturePx: number;
  }>(),
  {
    embedded: false,
    standby: false,
    pickingActive: true,
  },
);

const emit = defineEmits<{
  close: [];
  'update:enabled': [value: boolean];
  'update:mask': [value: number];
  'update:aperturePx': [value: number];
}>();

const rovingModeId = ref<SnapKindName>('endpoint');
const modeGridContainerRef = ref<HTMLElement | null>(null);
const panelBodyRef = ref<HTMLElement | null>(null);

const activeModeCount = computed(() =>
  SNAP_MODE_DESCRIPTORS.reduce((acc, mode) => acc + ((props.mask & mode.bit) !== 0 ? 1 : 0), 0),
);

const isEffectivelyActive = computed(
  () => props.enabled && !props.standby && activeModeCount.value > 0,
);

const isSubordinated = computed(
  () => !props.enabled || props.standby || activeModeCount.value === 0,
);

const isSelectAllSatisfied = computed(() => props.enabled && props.mask === SNAP_MASK_ALL);
const isClearAllSatisfied = computed(() => props.mask === 0);

function isModeEnabled(bit: number): boolean {
  return (props.mask & bit) !== 0;
}

function preserveFocusAfterPreset(triggerTestId: string): void {
  void nextTick(() => {
    const root = panelBodyRef.value;
    if (!root) return;
    const active = document.activeElement as HTMLElement | null;
    const isDropped =
      !active ||
      active === document.body ||
      !root.contains(active) ||
      (active instanceof HTMLButtonElement && active.disabled);
    if (!isDropped) return;

    const preferredOrder = ['btn-osnap-select-all', 'btn-osnap-clear-all'].filter(
      (id) => id !== triggerTestId,
    );

    for (const id of preferredOrder) {
      const btn = root.querySelector(`[data-testid="${id}"]`) as HTMLButtonElement | null;
      if (btn && !btn.disabled) {
        btn.focus();
        return;
      }
    }
    const modeInput = root.querySelector(
      `[data-testid="osnap-mode-${rovingModeId.value}"]`,
    ) as HTMLElement | null;
    (
      modeInput ?? (root.querySelector('[data-testid="snap-master-switch"]') as HTMLElement | null)
    )?.focus();
  });
}

function toggleMode(bit: number, checked: boolean): void {
  const next = checked ? (props.mask | bit) & SNAP_MASK_ALL : props.mask & ~bit;
  emit('update:mask', next);
  if (checked && !props.enabled) {
    emit('update:enabled', true);
  }
}

function handleSelectAll(): void {
  emit('update:mask', SNAP_MASK_ALL);
  if (!props.enabled) {
    emit('update:enabled', true);
  }
  preserveFocusAfterPreset('btn-osnap-select-all');
}

function handleClearAll(): void {
  emit('update:mask', 0);
  preserveFocusAfterPreset('btn-osnap-clear-all');
}

function handleResetAperture(): void {
  if (props.aperturePx === 12) return;
  const wasFocused =
    typeof document !== 'undefined' &&
    document.activeElement?.getAttribute('data-testid') === 'osnap-aperture-readout';
  emit('update:aperturePx', 12);
  if (wasFocused) {
    void nextTick(() => {
      const slider = panelBodyRef.value?.querySelector(
        '[data-testid="osnap-aperture-slider"]',
      ) as HTMLElement | null;
      slider?.focus();
    });
  }
}

function handleModeKeydown(ev: KeyboardEvent, mode: SnapModeDescriptor): void {
  if (ev.altKey || ev.ctrlKey || ev.metaKey) return;

  const total = SNAP_MODE_DESCRIPTORS.length;
  const idx = SNAP_MODE_DESCRIPTORS.findIndex((m) => m.id === mode.id);
  if (idx < 0) return;

  const isSingleCol = typeof window !== 'undefined' && window.innerWidth < 360;
  let targetId: SnapKindName | null = null;

  if (ev.key === 'Home') {
    targetId = SNAP_MODE_DESCRIPTORS[0]?.id ?? null;
  } else if (ev.key === 'End') {
    targetId = SNAP_MODE_DESCRIPTORS[total - 1]?.id ?? null;
  } else if (ev.key === 'ArrowRight') {
    targetId = SNAP_MODE_DESCRIPTORS[(idx + 1) % total]?.id ?? null;
  } else if (ev.key === 'ArrowLeft') {
    targetId = SNAP_MODE_DESCRIPTORS[(idx - 1 + total) % total]?.id ?? null;
  } else if (ev.key === 'ArrowDown') {
    targetId = isSingleCol
      ? (SNAP_MODE_DESCRIPTORS[(idx + 1) % total]?.id ?? null)
      : TWO_COL_DOWN_MAP[mode.id];
  } else if (ev.key === 'ArrowUp') {
    targetId = isSingleCol
      ? (SNAP_MODE_DESCRIPTORS[(idx - 1 + total) % total]?.id ?? null)
      : TWO_COL_UP_MAP[mode.id];
  }

  if (!targetId) return;
  ev.preventDefault();
  rovingModeId.value = targetId;
  const inputEl = modeGridContainerRef.value?.querySelector(
    `[data-testid="osnap-mode-${targetId}"]`,
  ) as HTMLElement | null;
  inputEl?.focus();
}

function tileClasses(bit: number): string {
  const selected = isModeEnabled(bit);
  if (selected && props.enabled && !props.standby) {
    return 'bg-focus-accent-surface border-focus-accent-border text-foreground font-medium forced-colors:border-[Highlight]';
  }
  if (selected) {
    return 'bg-surface-container border-outline text-text-secondary font-medium forced-colors:border-[Highlight]';
  }
  if (!props.enabled) {
    return 'bg-surface-dim border-border text-text-muted font-normal hover:border-outline hover:bg-surface-hover hover:text-foreground';
  }
  return 'bg-surface-dim border-border text-text-secondary font-normal hover:border-outline hover:bg-surface-hover hover:text-foreground';
}

function tileIconClasses(bit: number): string {
  const selected = isModeEnabled(bit);
  if (selected && props.enabled && !props.standby) {
    return 'text-focus-accent';
  }
  if (selected) {
    return 'text-text-secondary';
  }
  return 'text-text-muted';
}

function tileCheckClasses(): string {
  if (props.enabled && !props.standby) {
    return 'text-focus-accent forced-colors:text-[Highlight]';
  }
  return 'text-text-secondary forced-colors:text-[Highlight]';
}
</script>

<template>
  <component
    :is="embedded ? 'div' : FloatingPanel"
    v-bind="
      embedded
        ? {
            class:
              'flex flex-col max-h-[min(640px,calc(100dvh-var(--xcad-topbar-offset,60px)-64px))] overflow-hidden',
            'data-standby': standby ? 'true' : undefined,
            'data-testid': 'snap-settings-panel',
          }
        : {
            open,
            title: '捕捉设置',
            titleId: 'snap-settings-title',
            closeLabel: '关闭捕捉设置',
            closeTestId: 'snap-settings-close',
            placement: 'top-left',
            class:
              'max-w-[300px] w-[min(300px,calc(100vw-24px))] max-[640px]:max-w-[calc(100vw-90px)] max-[640px]:w-[min(300px,calc(100vw-90px))] max-h-[min(640px,calc(100vh-var(--xcad-topbar-offset,60px)-72px))]',
            'data-testid': 'snap-settings-panel',
          }
    "
    @close="emit('close')"
  >
    <template v-if="!embedded" #icon>
      <RiCrosshair2Line
        class="w-[15px] h-[15px] shrink-0"
        :class="isEffectivelyActive ? 'text-focus-accent' : 'text-text-secondary'"
        aria-hidden="true"
      />
    </template>

    <!-- Distilled Embedded Popover Header (aligned with sibling FloatingPanels) -->
    <header
      v-if="embedded"
      class="flex items-center justify-between gap-2 px-3 py-2.5 border-b border-border shrink-0"
    >
      <div class="flex items-center gap-1.5 min-w-0">
        <RiCrosshair2Line
          class="w-[15px] h-[15px] shrink-0"
          :class="isEffectivelyActive ? 'text-focus-accent' : 'text-text-secondary'"
          aria-hidden="true"
        />
        <h2
          id="snap-settings-title"
          class="m-0 font-sans text-section font-medium text-foreground truncate"
        >
          捕捉设置
        </h2>
      </div>
      <IconButton
        label="关闭捕捉设置"
        class="min-w-7 min-h-7 max-[640px]:min-w-9 max-[640px]:min-h-9 [@media(pointer:coarse)]:min-w-10 [@media(pointer:coarse)]:min-h-10 shrink-0"
        data-testid="snap-settings-close"
        @click="emit('close')"
      >
        <RiCloseLine class="w-[15px] h-[15px]" aria-hidden="true" />
      </IconButton>
    </header>

    <div ref="panelBodyRef" class="flex flex-col flex-1 min-h-0">
      <!-- Control 1: Single-line Master Switch (pinned above ScrollArea) -->
      <div class="px-3 py-1.5 border-b border-border-subtle shrink-0">
        <label
          for="snap-master-switch"
          class="flex items-center justify-between gap-2 min-h-8 cursor-pointer select-none"
          data-testid="snap-master-row"
        >
          <span class="font-sans text-control font-medium text-foreground truncate">对象捕捉</span>
          <Switch
            id="snap-master-switch"
            :model-value="enabled"
            tone="accent"
            aria-keyshortcuts="F3"
            data-testid="snap-master-switch"
            @update:model-value="emit('update:enabled', $event)"
          />
        </label>
      </div>

      <ScrollArea class="flex-1 min-h-0">
        <div class="flex flex-col" :data-osnap-subordinated="!enabled ? 'true' : undefined">
          <!-- Quiet Standby Context Note (only when rendered standalone without active drawing) -->
          <div
            v-if="standby"
            class="px-3 py-1.5 border-b border-border-subtle bg-surface-dim font-sans text-meta text-text-secondary"
            data-testid="osnap-standby-hint"
          >
            当前无活动图纸，打开图纸后自动生效
          </div>

          <!-- Control 2: Unified 2x4 Snap Mode Palette -->
          <div class="flex flex-col gap-2 px-3 pt-2 pb-2.5 border-b border-border-subtle">
            <div class="flex items-center justify-between gap-1">
              <span
                class="font-sans text-control font-medium"
                :class="!isSubordinated ? 'text-foreground' : 'text-text-secondary'"
              >
                捕捉模式
              </span>
              <div class="inline-flex items-center gap-0.5">
                <Button
                  variant="subtle"
                  size="sm"
                  class="min-h-7 px-1.5 py-0 font-sans text-meta font-normal"
                  :disabled="isSelectAllSatisfied"
                  data-testid="btn-osnap-select-all"
                  @click="handleSelectAll"
                >
                  全选
                </Button>
                <Button
                  variant="subtle"
                  size="sm"
                  class="min-h-7 px-1.5 py-0 font-sans text-meta font-normal"
                  :disabled="isClearAllSatisfied"
                  data-testid="btn-osnap-clear-all"
                  @click="handleClearAll"
                >
                  清空
                </Button>
              </div>
            </div>

            <div
              ref="modeGridContainerRef"
              class="grid grid-cols-2 max-[360px]:grid-cols-1 gap-1.5"
              role="toolbar"
              aria-label="对象捕捉模式"
              data-testid="osnap-mode-grid"
            >
              <label
                v-for="mode in SNAP_MODE_DESCRIPTORS"
                :key="mode.id"
                class="relative flex items-center justify-between gap-1.5 min-h-8 max-[640px]:min-h-9 [@media(pointer:coarse)]:min-h-10 px-2.5 py-0 rounded-sm border font-sans text-control cursor-pointer select-none transition-colors duration-100 ease-out motion-reduce:transition-none has-[input:focus-visible]:outline-2 has-[input:focus-visible]:outline-offset-1 has-[input:focus-visible]:outline-focus-accent-border"
                :class="tileClasses(mode.bit)"
                :data-testid="`osnap-tile-${mode.id}`"
                :data-selected="isModeEnabled(mode.bit) ? 'true' : 'false'"
              >
                <input
                  type="checkbox"
                  class="peer absolute inset-0 w-full h-full opacity-0 m-0 cursor-pointer"
                  :tabindex="mode.id === rovingModeId ? 0 : -1"
                  :checked="isModeEnabled(mode.bit)"
                  :aria-checked="isModeEnabled(mode.bit) ? 'true' : 'false'"
                  :data-testid="`osnap-mode-${mode.id}`"
                  @focus="rovingModeId = mode.id"
                  @keydown="handleModeKeydown($event, mode)"
                  @change="toggleMode(mode.bit, ($event.target as HTMLInputElement).checked)"
                />
                <span class="inline-flex items-center gap-1.5 min-w-0">
                  <SnapReticleIcon :kind="mode.id" :class="tileIconClasses(mode.bit)" />
                  <span class="truncate">{{ mode.label }}</span>
                </span>
                <RiCheckLine
                  v-if="isModeEnabled(mode.bit)"
                  class="w-3 h-3 shrink-0"
                  :class="tileCheckClasses()"
                  aria-hidden="true"
                  data-osnap-armed-indicator="true"
                />
              </label>
            </div>
          </div>

          <!-- Control 3: Full-Width Single-Column Aperture Slider -->
          <div class="flex flex-col gap-1 px-3 py-2.5">
            <div class="flex items-center justify-between gap-2">
              <label
                for="osnap-aperture-slider"
                class="font-sans text-control font-medium"
                :class="!isSubordinated ? 'text-foreground' : 'text-text-secondary'"
              >
                捕捉半径
              </label>
              <button
                type="button"
                class="border-0 bg-transparent p-0 font-sans text-control tabular-nums select-none rounded-sm transition-colors duration-100 ease-out motion-reduce:transition-none"
                :class="[
                  !isSubordinated ? 'text-foreground' : 'text-text-secondary',
                  aperturePx !== 12
                    ? 'cursor-pointer hover:text-focus-accent'
                    : 'cursor-default',
                ]"
                :disabled="aperturePx === 12"
                :aria-label="
                  aperturePx !== 12
                    ? `当前捕捉半径 ${aperturePx} px，点击恢复默认 12 px`
                    : `当前捕捉半径 ${aperturePx} px`
                "
                :title="aperturePx !== 12 ? '点击恢复默认 12 px' : undefined"
                data-testid="osnap-aperture-readout"
                @click="handleResetAperture"
                @dblclick="handleResetAperture"
              >
                {{ aperturePx }} px
              </button>
            </div>
            <Slider
              id="osnap-aperture-slider"
              :model-value="aperturePx"
              :min="6"
              :max="24"
              :step="1"
              :decimals="0"
              tone="accent"
              :subordinated="isSubordinated"
              class="w-full min-h-7"
              :aria-valuetext="`${aperturePx} px`"
              data-testid="osnap-aperture-slider"
              @dblclick="emit('update:aperturePx', 12)"
              @update:model-value="emit('update:aperturePx', $event)"
            />
          </div>
        </div>
      </ScrollArea>
    </div>
  </component>
</template>
