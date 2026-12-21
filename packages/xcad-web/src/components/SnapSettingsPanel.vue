<script setup lang="ts">
import { RiArrowDownSLine, RiCheckLine, RiCloseLine, RiCrosshair2Line } from '@remixicon/vue';
import { SNAP_MASK_ALL, SNAP_MASK_PERPENDICULAR, type SnapKindName, type WorldCoords } from '@xcad/sdk';
import { computed, nextTick, ref } from 'vue';
import {
  SNAP_MASK_RECOMMENDED,
  SNAP_MODE_DESCRIPTORS,
  SNAP_MODE_GROUPS,
  type SnapModeDescriptor,
} from '../snap-overlay';
import SnapReticleIcon from './SnapReticleIcon.vue';
import { Badge } from './ui/badge';
import { Button, IconButton } from './ui/button';
import { FloatingPanel } from './ui/floating-panel';
import { ScrollArea } from './ui/scroll-area';
import { Slider } from './ui/slider';
import { Switch } from './ui/switch';

const POLAR_ANGLE_PRESETS = [15, 30, 45, 90] as const;
const DEFAULT_MODE_HINT = '方向键移动，点击「仅」或按 S 独享';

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
    showTooltip?: boolean;
    hasBasePoint?: boolean;
    basePoint?: WorldCoords | null;
    basePointText?: string | null;
    preSoloMask?: number | null | undefined;
    preClearMask?: number | null | undefined;
    preClearSoloMask?: number | null | undefined;
  }>(),
  {
    embedded: false,
    standby: false,
    pickingActive: true,
    showTooltip: true,
    hasBasePoint: false,
    basePoint: null,
    basePointText: null,
    preSoloMask: undefined,
    preClearMask: undefined,
    preClearSoloMask: undefined,
  },
);

const emit = defineEmits<{
  close: [];
  'update:enabled': [value: boolean];
  'update:mask': [value: number];
  'update:aperturePx': [value: number];
  'update:showTooltip': [value: boolean];
  'update:preSoloMask': [value: number | null];
  'update:preClearMask': [value: number | null];
  'update:preClearSoloMask': [value: number | null];
  'clear-base-point': [];
}>();

const internalPreSoloMask = ref<number | null>(null);
const effectivePreSoloMask = computed<number | null>({
  get: () => (props.preSoloMask !== undefined ? props.preSoloMask : internalPreSoloMask.value),
  set: (val: number | null) => {
    internalPreSoloMask.value = val;
    emit('update:preSoloMask', val);
  },
});

const internalPreClearMask = ref<number | null>(null);
const preClearMask = computed<number | null>({
  get: () => (props.preClearMask !== undefined ? props.preClearMask : internalPreClearMask.value),
  set: (val: number | null) => {
    internalPreClearMask.value = val;
    emit('update:preClearMask', val);
  },
});

const internalPreClearSoloMask = ref<number | null>(null);
const preClearSoloMask = computed<number | null>({
  get: () =>
    props.preClearSoloMask !== undefined ? props.preClearSoloMask : internalPreClearSoloMask.value,
  set: (val: number | null) => {
    internalPreClearSoloMask.value = val;
    emit('update:preClearSoloMask', val);
  },
});
const activeDescriptionModeId = ref<SnapKindName | null>(null);
const rovingModeId = ref<SnapKindName>('endpoint');
const modeGridContainerRef = ref<HTMLElement | null>(null);
const panelBodyRef = ref<HTMLElement | null>(null);

const activeModeCount = computed(() =>
  SNAP_MODE_DESCRIPTORS.reduce((acc, mode) => acc + ((props.mask & mode.bit) !== 0 ? 1 : 0), 0),
);

const isArmedCalm = computed(
  () => props.enabled && !props.standby && !props.pickingActive && activeModeCount.value > 0,
);

const isEffectivelyActive = computed(
  () => props.enabled && !props.standby && activeModeCount.value > 0,
);

const isSubordinated = computed(
  () => !props.enabled || props.standby || activeModeCount.value === 0,
);

const isPerpEnabled = computed(() => (props.mask & SNAP_MASK_PERPENDICULAR) !== 0);

const formattedBasePointText = computed<string | null>(() => {
  if (props.basePointText) return props.basePointText;
  if (props.basePoint) return `(${props.basePoint.x.toFixed(1)}, ${props.basePoint.y.toFixed(1)})`;
  return null;
});

const statusBadgeText = computed(() => {
  if (!props.enabled) return '已关闭';
  if (isArmedCalm.value) return `已就绪 · ${activeModeCount.value}/7`;
  return `${activeModeCount.value}/7`;
});

const activeSoloMode = computed<SnapModeDescriptor | null>(() => {
  if (effectivePreSoloMask.value === null || activeModeCount.value !== 1) return null;
  return SNAP_MODE_DESCRIPTORS.find((m) => (props.mask & m.bit) !== 0) ?? null;
});

const inlineModeDescription = computed(() => {
  if (activeDescriptionModeId.value) {
    const desc = SNAP_MODE_DESCRIPTORS.find((m) => m.id === activeDescriptionModeId.value);
    if (desc) return `${desc.label}：${desc.description}`;
  }
  return DEFAULT_MODE_HINT;
});

const isRecommendedSatisfied = computed(
  () => props.enabled && props.mask === SNAP_MASK_RECOMMENDED,
);
const isSelectAllSatisfied = computed(() => props.enabled && props.mask === SNAP_MASK_ALL);
const isClearAllSatisfied = computed(() => props.mask === 0);

function isModeEnabled(bit: number): boolean {
  return (props.mask & bit) !== 0;
}

function isSoloActive(bit: number): boolean {
  return props.mask === bit && effectivePreSoloMask.value !== null;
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

    const preferredOrder = [
      'btn-osnap-recommended',
      'btn-osnap-select-all',
      'btn-osnap-clear-all',
    ].filter((id) => id !== triggerTestId);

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
    (modeInput ?? (root.querySelector('[data-testid="snap-master-switch"]') as HTMLElement | null))?.focus();
  });
}

function toggleMode(bit: number, checked: boolean): void {
  effectivePreSoloMask.value = null;
  preClearMask.value = null;
  preClearSoloMask.value = null;
  const next = checked ? (props.mask | bit) & SNAP_MASK_ALL : props.mask & ~bit;
  emit('update:mask', next);
}

function handleSolo(bit: number): void {
  preClearMask.value = null;
  preClearSoloMask.value = null;
  if (props.mask === bit && effectivePreSoloMask.value !== null) {
    const restored = effectivePreSoloMask.value;
    effectivePreSoloMask.value = null;
    emit('update:mask', restored);
    if (!props.enabled) {
      emit('update:enabled', true);
    }
    return;
  }
  if (effectivePreSoloMask.value === null && props.mask !== bit && props.mask !== 0) {
    effectivePreSoloMask.value = props.mask;
  }
  emit('update:mask', bit & SNAP_MASK_ALL);
  if (!props.enabled) {
    emit('update:enabled', true);
  }
}

function handleRestoreSolo(): void {
  if (effectivePreSoloMask.value === null) return;
  const restored = effectivePreSoloMask.value;
  effectivePreSoloMask.value = null;
  emit('update:mask', restored);
  if (!props.enabled) {
    emit('update:enabled', true);
  }
}

function handleRecommended(): void {
  effectivePreSoloMask.value = null;
  preClearMask.value = null;
  preClearSoloMask.value = null;
  emit('update:mask', SNAP_MASK_RECOMMENDED);
  if (!props.enabled) {
    emit('update:enabled', true);
  }
  preserveFocusAfterPreset('btn-osnap-recommended');
}

function handleSelectAll(): void {
  effectivePreSoloMask.value = null;
  preClearMask.value = null;
  preClearSoloMask.value = null;
  emit('update:mask', SNAP_MASK_ALL);
  if (!props.enabled) {
    emit('update:enabled', true);
  }
  preserveFocusAfterPreset('btn-osnap-select-all');
}

function handleClearAll(): void {
  if (props.mask !== 0) {
    preClearMask.value = props.mask;
    preClearSoloMask.value = effectivePreSoloMask.value;
  }
  effectivePreSoloMask.value = null;
  emit('update:mask', 0);
  preserveFocusAfterPreset('btn-osnap-clear-all');
}

function handleRestoreClear(): void {
  if (preClearMask.value === null) return;
  const restored = preClearMask.value;
  const restoredSolo = preClearSoloMask.value;
  preClearMask.value = null;
  preClearSoloMask.value = null;
  emit('update:mask', restored);
  if (restoredSolo !== null && restored !== 0 && (restored & (restored - 1)) === 0) {
    effectivePreSoloMask.value = restoredSolo;
  }
  if (!props.enabled) {
    emit('update:enabled', true);
  }
}

function handleModeKeydown(ev: KeyboardEvent, mode: SnapModeDescriptor): void {
  if (ev.altKey || ev.ctrlKey || ev.metaKey) return;
  if (ev.key === 's' || ev.key === 'S') {
    ev.preventDefault();
    if (ev.repeat) return;
    handleSolo(mode.bit);
    return;
  }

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

function handleEnablePerp(): void {
  effectivePreSoloMask.value = null;
  preClearMask.value = null;
  preClearSoloMask.value = null;
  emit('update:mask', (props.mask | SNAP_MASK_PERPENDICULAR) & SNAP_MASK_ALL);
  if (!props.enabled) {
    emit('update:enabled', true);
  }
  void nextTick(() => {
    const root = panelBodyRef.value;
    if (!root) return;
    const nextFocus =
      (root.querySelector('[data-testid="btn-osnap-clear-base"]') as HTMLElement | null) ??
      (root.querySelector('[data-testid="osnap-mode-perpendicular"]') as HTMLElement | null);
    nextFocus?.focus();
  });
}

function handleUpcomingToggle(ev: Event): void {
  const detailsEl = ev.target as HTMLDetailsElement | null;
  if (!detailsEl || !detailsEl.open) return;
  void nextTick(() => {
    detailsEl.scrollIntoView({ block: 'nearest' });
  });
}

function tileClasses(bit: number): string {
  const selected = isModeEnabled(bit);
  if (selected && props.enabled && !props.standby) {
    return 'bg-focus-accent-surface border-focus-accent-border text-foreground forced-colors:border-[Highlight]';
  }
  if (selected) {
    return 'bg-surface-container border-outline text-foreground forced-colors:border-[Highlight]';
  }
  if (!props.enabled) {
    return 'bg-transparent border-outline text-text-muted hover:bg-surface-hover hover:text-foreground';
  }
  return 'bg-transparent border-outline text-text-secondary hover:bg-surface-hover hover:text-foreground';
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

function tileSoloClasses(bit: number): string {
  const solo = isSoloActive(bit);
  const selectedLive = isModeEnabled(bit) && props.enabled && !props.standby;
  if (solo) {
    return isEffectivelyActive.value
      ? 'opacity-100 pointer-events-auto text-focus-accent'
      : 'opacity-100 pointer-events-auto text-foreground';
  }
  const baseText = selectedLive ? 'text-foreground' : 'text-text-secondary';
  return `${baseText} opacity-0 pointer-events-none group-hover:opacity-100 group-hover:pointer-events-auto group-focus-within:opacity-100 group-focus-within:pointer-events-auto focus-visible:opacity-100 focus-visible:pointer-events-auto max-[640px]:opacity-100 max-[640px]:pointer-events-auto [@media(hover:none)]:opacity-100 [@media(hover:none)]:pointer-events-auto`;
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

    <template v-if="!embedded" #title-meta>
      <Badge v-if="standby && enabled" data-testid="osnap-standby-badge">待机</Badge>
      <Badge mono data-testid="osnap-active-count">{{ statusBadgeText }}</Badge>
    </template>

    <!-- Compact Embedded Popover Header -->
    <header
      v-if="embedded"
      class="flex items-center justify-between gap-2 px-3 py-1.5 border-b border-border shrink-0"
    >
      <div class="flex items-center gap-1.5 min-w-0">
        <RiCrosshair2Line
          class="w-[15px] h-[15px] shrink-0"
          :class="isEffectivelyActive ? 'text-focus-accent' : 'text-text-secondary'"
          aria-hidden="true"
        />
        <h2
          id="snap-settings-title"
          class="m-0 text-section font-medium text-foreground truncate"
        >
          捕捉设置
        </h2>
        <Badge v-if="standby && enabled" data-testid="osnap-standby-badge">待机</Badge>
        <Badge mono data-testid="osnap-active-count">{{ statusBadgeText }}</Badge>
      </div>
      <div class="inline-flex items-center gap-1.5 shrink-0">
        <span
          class="font-mono text-meta text-text-muted shrink-0"
          title="快捷键 Shift+F3 打开或关闭捕捉设置"
          data-testid="osnap-header-shortcut"
        >
          Shift+F3
        </span>
        <IconButton
          label="关闭捕捉设置"
          class="min-w-7 min-h-7 max-[640px]:min-w-9 max-[640px]:min-h-9 [@media(pointer:coarse)]:min-w-10 [@media(pointer:coarse)]:min-h-10"
          data-testid="snap-settings-close"
          @click="emit('close')"
        >
          <RiCloseLine class="w-4 h-4" aria-hidden="true" />
        </IconButton>
      </div>
    </header>

    <div ref="panelBodyRef" class="flex flex-col flex-1 min-h-0">
      <!-- Pinned Master F3 Switch (always visible above ScrollArea) + Scope Subtitle (F20) -->
      <div class="flex flex-col gap-0.5 px-3 py-1 border-b border-border-subtle shrink-0">
        <label
          for="snap-master-switch"
          class="flex items-center justify-between gap-2 min-h-8 cursor-pointer select-none"
          data-testid="snap-master-row"
        >
          <span class="inline-flex items-center gap-2 min-w-0">
            <span class="text-control font-medium text-foreground truncate">启用对象捕捉</span>
            <span class="font-mono text-meta text-text-secondary shrink-0">F3</span>
          </span>
          <Switch
            id="snap-master-switch"
            :model-value="enabled"
            :tone="isEffectivelyActive ? 'focus' : 'accent'"
            data-testid="snap-master-switch"
            @update:model-value="emit('update:enabled', $event)"
          />
        </label>
        <p
          class="m-0 pb-0.5 text-meta text-text-secondary truncate"
          title="测量、批注与配准选点时自动吸附；按住 Alt 可临时预览"
          data-testid="osnap-scope-subtitle"
        >
          测量、批注与配准自动吸附；按住 Alt 临时预览
        </p>
      </div>

      <ScrollArea class="flex-1 min-h-0">
        <div class="flex flex-col">

        <!-- Quiet Standby Context Note -->
        <div
          v-if="standby"
          class="px-3 py-1 border-b border-border-subtle bg-surface-dim text-meta text-text-secondary"
          data-testid="osnap-standby-hint"
        >
          当前无活动图纸，打开图纸后自动生效
        </div>

        <!-- Snap Modes Section Header + Batch Presets (>=28px hit targets, 4px gap) -->
        <div class="flex items-center justify-between gap-1 px-3 pt-1.5 pb-1">
          <span class="text-meta font-medium text-text-secondary">对象捕捉模式</span>
          <div class="inline-flex items-center gap-1">
            <Button
              variant="subtle"
              size="sm"
              class="min-h-7 px-1.5 py-0 text-meta"
              title="开启 5 项核心精准特征点（默认关闭易干扰端点拾取的象限点与最近点）"
              :disabled="isRecommendedSatisfied"
              data-testid="btn-osnap-recommended"
              @click="handleRecommended"
            >
              推荐
            </Button>
            <Button
              variant="subtle"
              size="sm"
              class="min-h-7 px-1.5 py-0 text-meta"
              :disabled="isSelectAllSatisfied"
              data-testid="btn-osnap-select-all"
              @click="handleSelectAll"
            >
              全选
            </Button>
            <Button
              variant="subtle"
              size="sm"
              class="min-h-7 px-1.5 py-0 text-meta"
              :disabled="isClearAllSatisfied"
              data-testid="btn-osnap-clear-all"
              @click="handleClearAll"
            >
              清空
            </Button>
          </div>
        </div>

        <!-- Active Solo Restore Banner -->
        <div
          v-if="activeSoloMode"
          class="flex items-center justify-between gap-2 px-3 pb-1 text-meta text-text-secondary"
          data-testid="osnap-solo-banner"
        >
          <span class="truncate">当前独享：仅·{{ activeSoloMode.label }}</span>
          <Button
            variant="subtle"
            size="sm"
            class="min-h-7 px-1.5 py-0 text-meta shrink-0"
            data-testid="btn-osnap-restore-solo"
            @click="handleRestoreSolo"
          >
            恢复先前
          </Button>
        </div>

        <!-- Empty-Mask Inline Diagnostic + Recommended Recovery + Undo Clear -->
        <div
          v-if="enabled && activeModeCount === 0"
          class="flex items-center justify-between gap-1.5 px-3 pb-1 text-meta text-status-warning"
          role="status"
          data-testid="osnap-empty-mask-hint"
        >
          <span class="truncate">未选模式，当前不会吸附</span>
          <div class="inline-flex items-center gap-1 shrink-0">
            <Button
              variant="subtle"
              size="sm"
              class="min-h-7 px-1.5 py-0 text-meta shrink-0"
              data-testid="btn-osnap-empty-recommended"
              @click="handleRecommended"
            >
              推荐
            </Button>
            <Button
              v-if="preClearMask !== null"
              variant="subtle"
              size="sm"
              class="min-h-7 px-1.5 py-0 text-meta shrink-0"
              data-testid="btn-osnap-restore-clear"
              @click="handleRestoreClear"
            >
              撤销清空
            </Button>
          </div>
        </div>

        <!-- Dependent Controls Container (contrast-safe semantic subordination when master is OFF) -->
        <div class="flex flex-col" :data-osnap-subordinated="!enabled ? 'true' : undefined">
          <!-- Chunked (<=4 items/group) 2-Column Selectable Geometric Tile Grid (WAI-ARIA composite toolbar) -->
          <div
            ref="modeGridContainerRef"
            class="flex flex-col gap-1.5 px-3 pb-1.5"
            role="toolbar"
            aria-label="对象捕捉模式"
          >
            <div
              v-for="group in SNAP_MODE_GROUPS"
              :key="group.id"
              role="group"
              :aria-labelledby="`osnap-group-${group.id}`"
              class="flex flex-col gap-1"
              data-testid="osnap-mode-group"
            >
              <span :id="`osnap-group-${group.id}`" class="text-meta text-text-muted">
                {{ group.label }}
              </span>
              <div
                class="grid grid-cols-2 max-[360px]:grid-cols-1 gap-1"
                data-testid="osnap-mode-grid"
              >
                <div
                  v-for="mode in group.modes"
                  :key="mode.id"
                  :title="mode.description"
                  class="group relative flex items-center justify-between gap-1 min-h-8 max-[640px]:min-h-9 [@media(pointer:coarse)]:min-h-10 pl-2 pr-0 py-0 rounded-sm border transition-colors duration-100 ease-out motion-reduce:transition-none has-[input:focus-visible]:outline-2 has-[input:focus-visible]:outline-offset-1 has-[input:focus-visible]:outline-accent"
                  :class="tileClasses(mode.bit)"
                  :data-testid="`osnap-tile-${mode.id}`"
                  :data-selected="isModeEnabled(mode.bit) ? 'true' : 'false'"
                  @mouseenter="activeDescriptionModeId = mode.id"
                  @mouseleave="
                    if (activeDescriptionModeId === mode.id) activeDescriptionModeId = null;
                  "
                >
                  <label
                    class="relative flex items-center gap-1.5 min-w-0 flex-1 min-h-7 cursor-pointer select-none"
                  >
                    <input
                      type="checkbox"
                      class="peer absolute inset-0 w-full h-full opacity-0 m-0 cursor-pointer"
                      :tabindex="mode.id === rovingModeId ? 0 : -1"
                      aria-keyshortcuts="S"
                      aria-describedby="osnap-mode-description"
                      :checked="isModeEnabled(mode.bit)"
                      :aria-checked="isModeEnabled(mode.bit) ? 'true' : 'false'"
                      :data-testid="`osnap-mode-${mode.id}`"
                      @focus="
                        rovingModeId = mode.id;
                        activeDescriptionModeId = mode.id;
                      "
                      @blur="
                        if (activeDescriptionModeId === mode.id) activeDescriptionModeId = null;
                      "
                      @keydown="handleModeKeydown($event, mode)"
                      @change="toggleMode(mode.bit, ($event.target as HTMLInputElement).checked)"
                    />
                    <SnapReticleIcon :kind="mode.id" :class="tileIconClasses(mode.bit)" />
                    <span class="text-control truncate">{{ mode.label }}</span>
                    <RiCheckLine
                      v-if="isModeEnabled(mode.bit)"
                      class="w-3 h-3 shrink-0"
                      :class="tileCheckClasses()"
                      aria-hidden="true"
                      data-osnap-armed-indicator="true"
                    />
                  </label>
                  <button
                    type="button"
                    tabindex="-1"
                    :aria-pressed="isSoloActive(mode.bit) ? 'true' : undefined"
                    :aria-label="
                      isSoloActive(mode.bit) ? '恢复独享前的捕捉模式' : `仅启用${mode.label}`
                    "
                    :title="
                      isSoloActive(mode.bit) ? '恢复独享前的捕捉模式' : `仅启用${mode.label}`
                    "
                    class="inline-flex items-center justify-center min-w-7 min-h-[30px] max-[640px]:min-h-[34px] [@media(pointer:coarse)]:min-h-[38px] px-1.5 border-l border-border-subtle rounded-none rounded-r-[5px] text-meta transition-opacity duration-100 ease-out motion-reduce:transition-none shrink-0 cursor-pointer hover:bg-surface-hover hover:text-foreground focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-accent"
                    :class="tileSoloClasses(mode.bit)"
                    :data-testid="`btn-osnap-solo-${mode.id}`"
                    @keydown="handleModeKeydown($event, mode)"
                    @click.stop="handleSolo(mode.bit)"
                  >
                    {{ isSoloActive(mode.bit) ? '恢复' : '仅' }}
                  </button>
                </div>
              </div>
            </div>
          </div>

          <!-- Inline Mode Description Row (accessible to touch, keyboard & screen readers) -->
          <p
            id="osnap-mode-description"
            class="m-0 px-3 pb-1.5 text-meta text-text-secondary truncate min-h-4"
            :title="inlineModeDescription"
            data-testid="osnap-mode-description"
          >
            {{ inlineModeDescription }}
          </p>

          <!-- Aperture + Honest 1:1 2R Radial Preview (56x56 well) + Tooltip Controls -->
          <div class="flex flex-col gap-1 px-3 py-1.5 border-t border-border-subtle">
            <div class="flex items-center gap-2.5">
              <div class="flex flex-col gap-1 flex-1 min-w-0">
                <div class="flex items-center justify-between gap-2">
                  <label for="osnap-aperture-slider" class="text-meta text-text-secondary">
                    靶框捕捉半径
                  </label>
                  <span
                    class="font-mono text-meta tabular-nums cursor-pointer select-none"
                    :class="!isSubordinated ? 'text-foreground' : 'text-text-secondary'"
                    title="双击恢复默认 12 px"
                    data-testid="osnap-aperture-readout"
                    @dblclick="emit('update:aperturePx', 12)"
                  >
                    {{ aperturePx }} px
                  </span>
                </div>
                <Slider
                  id="osnap-aperture-slider"
                  :model-value="aperturePx"
                  :min="6"
                  :max="24"
                  :step="1"
                  :decimals="0"
                  :tone="isEffectivelyActive ? 'focus' : 'accent'"
                  :subordinated="isSubordinated"
                  class="w-full min-h-7"
                  title="双击恢复默认 12 px"
                  :aria-valuetext="`${aperturePx} px`"
                  data-testid="osnap-aperture-slider"
                  @dblclick="emit('update:aperturePx', 12)"
                  @update:model-value="emit('update:aperturePx', $event)"
                />
              </div>

              <span
                class="relative inline-flex items-center justify-center w-14 h-14 rounded-sm border border-border-subtle bg-surface-dim shrink-0 overflow-hidden"
                :title="`实际捕捉靶框预览：半径 ±${aperturePx} px（直径 ${aperturePx * 2}×${aperturePx * 2} px）`"
                aria-hidden="true"
                data-testid="osnap-aperture-preview"
              >
                <span class="pointer-events-none absolute inset-x-1 top-1/2 h-px bg-border-subtle" />
                <span class="pointer-events-none absolute inset-y-1 left-1/2 w-px bg-border-subtle" />
                <span
                  class="relative inline-flex items-center justify-center border border-dashed transition-all duration-100 ease-out motion-reduce:transition-none"
                  :class="isEffectivelyActive ? 'border-focus-accent' : 'border-outline'"
                  :style="{ width: `${aperturePx * 2}px`, height: `${aperturePx * 2}px` }"
                  :data-aperture-radius="aperturePx"
                  data-testid="osnap-aperture-preview-box"
                >
                  <span
                    class="block w-0.5 h-0.5"
                    :class="isEffectivelyActive ? 'bg-focus-accent' : 'bg-outline'"
                    data-testid="osnap-aperture-preview-center"
                  />
                </span>
              </span>
            </div>

            <label
              for="snap-tooltip-switch"
              class="flex items-center justify-between gap-2 min-h-8 cursor-pointer select-none"
              data-testid="snap-tooltip-row"
            >
              <span
                class="text-control"
                :class="!isSubordinated ? 'text-foreground' : 'text-text-secondary'"
              >
                显示捕捉提示标签
              </span>
              <Switch
                id="snap-tooltip-switch"
                :model-value="Boolean(showTooltip)"
                :tone="isEffectivelyActive ? 'focus' : 'accent'"
                :subordinated="isSubordinated"
                data-testid="snap-tooltip-switch"
                @update:model-value="emit('update:showTooltip', $event)"
              />
            </label>

            <div class="flex items-center justify-between gap-1.5">
              <span
                v-if="hasBasePoint && !isPerpEnabled"
                class="text-meta text-status-warning truncate"
                title="已设垂足基准，但「垂足」未开启"
                data-testid="osnap-perp-hint"
              >
                已设垂足基准，但「垂足」未开启
              </span>
              <span
                v-else-if="hasBasePoint && formattedBasePointText"
                class="font-mono text-meta text-text-secondary tabular-nums truncate"
                :title="`已锁定垂足基准 ${formattedBasePointText}`"
                data-testid="osnap-perp-hint"
              >
                已锁定垂足基准 {{ formattedBasePointText }}
              </span>
              <span
                v-else-if="hasBasePoint"
                class="text-meta text-text-secondary truncate"
                data-testid="osnap-perp-hint"
              >
                已锁定垂足参考基准点
              </span>
              <span
                v-else
                class="text-meta text-text-secondary truncate"
                title="测量首点自动作为垂足基准；Alt+点击画布可手动指定"
                data-testid="osnap-perp-hint"
              >
                测量首点自动作为垂足基准，Alt+点击手动指定
              </span>
              <div v-if="hasBasePoint" class="inline-flex items-center gap-1 shrink-0">
                <Button
                  v-if="!isPerpEnabled"
                  variant="subtle"
                  size="sm"
                  class="min-h-7 px-1.5 py-0 text-meta shrink-0"
                  data-testid="btn-osnap-enable-perp"
                  @click="handleEnablePerp"
                >
                  启用
                </Button>
                <Button
                  variant="subtle"
                  size="sm"
                  class="min-h-7 px-1.5 py-0 text-meta shrink-0"
                  data-testid="btn-osnap-clear-base"
                  @click="emit('clear-base-point')"
                >
                  清除
                </Button>
              </div>
            </div>
          </div>
        </div>

        <!-- Upcoming Capabilities (Collapsed by default, zero developer jargon, plain text angles) -->
        <details
          class="group border-t border-border-subtle px-3 py-1"
          data-testid="osnap-upcoming-disclosure"
          @toggle="handleUpcomingToggle"
        >
          <summary
            class="flex items-center justify-between gap-2 min-h-7 text-meta text-text-secondary cursor-pointer select-none list-none"
          >
            <span class="inline-flex items-center gap-1.5">
              <RiArrowDownSLine
                class="w-3.5 h-3.5 shrink-0 transition-transform duration-100 ease-out motion-reduce:transition-none group-open:rotate-180"
                aria-hidden="true"
              />
              <span>更多规划能力</span>
            </span>
            <Badge>待实现</Badge>
          </summary>

          <div class="flex flex-col gap-2 pt-2 pb-1">
            <div class="flex items-center justify-between gap-2">
              <span class="inline-flex items-center gap-1.5 min-w-0">
                <SnapReticleIcon kind="tangent" class="text-text-muted" />
                <span class="text-control text-text-muted truncate">切点</span>
              </span>
              <Badge
                title="规划能力：切点捕捉（待实现）"
                data-testid="osnap-mode-tangent-disabled"
              >
                待实现
              </Badge>
            </div>

            <div class="flex items-center justify-between gap-2">
              <div class="flex flex-col gap-0.5 min-w-0">
                <span class="text-control text-text-muted">极轴追踪</span>
                <span
                  class="inline-flex items-center gap-1 font-mono text-meta text-text-muted tabular-nums"
                  aria-label="极轴增量角度（待实现）"
                >
                  <template v-for="(deg, idx) in POLAR_ANGLE_PRESETS" :key="deg">
                    <span v-if="idx > 0" aria-hidden="true">·</span>
                    <span
                      title="规划能力：极轴增量角度（待实现）"
                      :data-testid="`snap-polar-angle-${deg}`"
                    >
                      {{ deg }}°
                    </span>
                  </template>
                </span>
              </div>
              <Badge
                title="规划能力：极轴追踪（待实现）"
                data-testid="snap-polar-tracking-disabled"
              >
                待实现
              </Badge>
            </div>
          </div>
        </details>
        </div>
      </ScrollArea>
    </div>
  </component>
</template>
