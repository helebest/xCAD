<script setup lang="ts">
import { RiArrowDownSLine, RiCloseLine, RiCrosshair2Line } from '@remixicon/vue';
import { SNAP_MASK_ALL } from '@xcad/sdk';
import { computed, ref } from 'vue';
import {
  SNAP_MASK_RECOMMENDED,
  SNAP_MODE_DESCRIPTORS,
  SNAP_MODE_GROUPS,
} from '../snap-overlay';
import SnapReticleIcon from './SnapReticleIcon.vue';
import { Badge } from './ui/badge';
import { Button, IconButton } from './ui/button';
import { FloatingPanel } from './ui/floating-panel';
import { ScrollArea } from './ui/scroll-area';
import { Slider } from './ui/slider';
import { Switch } from './ui/switch';

const POLAR_ANGLE_PRESETS = [15, 30, 45, 90] as const;

const props = withDefaults(
  defineProps<{
    open: boolean;
    embedded?: boolean;
    standby?: boolean;
    enabled: boolean;
    mask: number;
    aperturePx: number;
    showTooltip?: boolean;
    hasBasePoint?: boolean;
    preSoloMask?: number | null | undefined;
  }>(),
  {
    embedded: false,
    standby: false,
    showTooltip: true,
    hasBasePoint: false,
    preSoloMask: undefined,
  },
);

const emit = defineEmits<{
  close: [];
  'update:enabled': [value: boolean];
  'update:mask': [value: number];
  'update:aperturePx': [value: number];
  'update:showTooltip': [value: boolean];
  'update:preSoloMask': [value: number | null];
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

const activeModeCount = computed(() =>
  SNAP_MODE_DESCRIPTORS.reduce((acc, mode) => acc + ((props.mask & mode.bit) !== 0 ? 1 : 0), 0),
);

const isEffectivelyActive = computed(
  () => props.enabled && !props.standby && activeModeCount.value > 0,
);

const isSubordinated = computed(() => !props.enabled || props.standby);

const statusBadgeText = computed(() => {
  if (!props.enabled) return '已关闭';
  return `${activeModeCount.value}/7`;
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

function toggleMode(bit: number, checked: boolean): void {
  effectivePreSoloMask.value = null;
  const next = checked ? (props.mask | bit) & SNAP_MASK_ALL : props.mask & ~bit;
  emit('update:mask', next);
  if (!props.enabled && (checked || next !== 0)) {
    emit('update:enabled', true);
  }
}

function handleSolo(bit: number): void {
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

function handleRecommended(): void {
  effectivePreSoloMask.value = null;
  emit('update:mask', SNAP_MASK_RECOMMENDED);
  if (!props.enabled) {
    emit('update:enabled', true);
  }
}

function handleSelectAll(): void {
  effectivePreSoloMask.value = null;
  emit('update:mask', SNAP_MASK_ALL);
  if (!props.enabled) {
    emit('update:enabled', true);
  }
}

function handleClearAll(): void {
  effectivePreSoloMask.value = null;
  emit('update:mask', 0);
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
    return 'bg-surface-dim border-border-subtle text-text-muted hover:bg-surface-hover hover:text-foreground';
  }
  return 'bg-surface-dim border-border text-text-secondary hover:bg-surface-hover hover:text-foreground';
}

function tileIconClasses(bit: number): string {
  const selected = isModeEnabled(bit);
  if (selected && props.enabled && !props.standby) {
    return 'text-focus-accent';
  }
  if (selected) {
    return 'text-foreground';
  }
  return 'text-text-muted';
}

function tileArmedDotClasses(): string {
  if (props.enabled && !props.standby) {
    return 'hidden forced-colors:inline-block forced-colors:bg-[Highlight]';
  }
  return 'bg-foreground forced-colors:bg-[Highlight]';
}
</script>

<template>
  <component
    :is="embedded ? 'div' : FloatingPanel"
    v-bind="
      embedded
        ? {
            class: standby
              ? 'flex flex-col max-h-[min(600px,calc(100dvh-var(--xcad-topbar-offset,60px)-64px))] max-[899px]:max-h-[min(256px,max(180px,calc(50dvh-180px)),calc(100dvh-var(--xcad-topbar-offset,60px)-64px))] overflow-hidden'
              : 'flex flex-col max-h-[min(600px,calc(100dvh-var(--xcad-topbar-offset,60px)-64px))] overflow-hidden',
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
              'max-w-[300px] w-[min(300px,calc(100vw-24px))] max-[640px]:max-w-[calc(100vw-88px)] max-[640px]:w-[min(300px,calc(100vw-88px))] max-h-[min(600px,calc(100vh-var(--xcad-topbar-offset,60px)-72px))]',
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
        <Badge mono data-testid="osnap-active-count">{{ statusBadgeText }}</Badge>
      </div>
      <IconButton
        label="关闭捕捉设置"
        class="min-w-7 min-h-7"
        data-testid="snap-settings-close"
        @click="emit('close')"
      >
        <RiCloseLine class="w-4 h-4" aria-hidden="true" />
      </IconButton>
    </header>

    <ScrollArea class="flex-1 min-h-0">
      <div class="flex flex-col">
        <!-- Master F3 Switch (Full-row clickable label, >=32px hit height) -->
        <div class="px-3 py-0.5 border-b border-border-subtle">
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
        </div>

        <!-- Quiet Standby Context Note -->
        <div
          v-if="standby"
          class="px-3 py-1 border-b border-border-subtle bg-surface-dim text-meta text-text-secondary"
          data-testid="osnap-standby-hint"
        >
          当前无活动图纸，打开图纸后自动生效
        </div>

        <!-- Snap Modes Section Header + Batch Presets (kept full contrast as wake triggers) -->
        <div class="flex items-center justify-between gap-1 px-3 pt-1.5 pb-1">
          <span class="text-meta font-medium text-text-secondary">对象捕捉模式</span>
          <div class="inline-flex items-center gap-0.5">
            <Button
              variant="subtle"
              size="sm"
              class="min-h-6 px-1.5 py-0 text-meta"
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
              class="min-h-6 px-1.5 py-0 text-meta"
              :disabled="isSelectAllSatisfied"
              data-testid="btn-osnap-select-all"
              @click="handleSelectAll"
            >
              全选
            </Button>
            <Button
              variant="subtle"
              size="sm"
              class="min-h-6 px-1.5 py-0 text-meta"
              :disabled="isClearAllSatisfied"
              data-testid="btn-osnap-clear-all"
              @click="handleClearAll"
            >
              清空
            </Button>
          </div>
        </div>

        <!-- Empty-Mask Inline Diagnostic (enabled && 0/7) -->
        <div
          v-if="enabled && activeModeCount === 0"
          class="px-3 pb-1 text-meta text-text-secondary"
          role="status"
          data-testid="osnap-empty-mask-hint"
        >
          未选任何捕捉模式 — 点击「推荐」恢复常用精准捕捉
        </div>

        <!-- Dependent Controls Container (contrast-safe semantic subordination when master is OFF) -->
        <div class="flex flex-col" :data-osnap-subordinated="!enabled ? 'true' : undefined">
          <!-- Chunked (<=4 items/group) 2-Column Selectable Geometric Tile Grid -->
          <div class="flex flex-col gap-1.5 px-3 pb-2" role="group" aria-label="对象捕捉模式">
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
                class="grid grid-cols-2 max-[359px]:grid-cols-1 gap-1"
                data-testid="osnap-mode-grid"
              >
                <div
                  v-for="mode in group.modes"
                  :key="mode.id"
                  :title="mode.description"
                  class="group relative flex items-center justify-between gap-1 min-h-8 px-2 py-0.5 rounded-sm border transition-colors duration-100 ease-out motion-reduce:transition-none has-[input:focus-visible]:outline-2 has-[input:focus-visible]:outline-offset-1 has-[input:focus-visible]:outline-accent"
                  :class="tileClasses(mode.bit)"
                  :data-testid="`osnap-tile-${mode.id}`"
                  :data-selected="isModeEnabled(mode.bit) ? 'true' : 'false'"
                >
                  <label
                    class="relative flex items-center gap-1.5 min-w-0 flex-1 min-h-7 cursor-pointer select-none"
                  >
                    <input
                      type="checkbox"
                      class="peer absolute inset-0 w-full h-full opacity-0 m-0 cursor-pointer"
                      :checked="isModeEnabled(mode.bit)"
                      :aria-checked="isModeEnabled(mode.bit) ? 'true' : 'false'"
                      :data-testid="`osnap-mode-${mode.id}`"
                      @change="toggleMode(mode.bit, ($event.target as HTMLInputElement).checked)"
                    />
                    <SnapReticleIcon :kind="mode.id" :class="tileIconClasses(mode.bit)" />
                    <span class="text-control truncate">{{ mode.label }}</span>
                    <span
                      v-if="isModeEnabled(mode.bit)"
                      aria-hidden="true"
                      class="w-1.5 h-1.5 rounded-sm shrink-0"
                      :class="tileArmedDotClasses()"
                      data-osnap-armed-indicator="true"
                    />
                  </label>
                  <button
                    type="button"
                    :aria-pressed="isSoloActive(mode.bit) ? 'true' : undefined"
                    :aria-label="
                      isSoloActive(mode.bit) ? '恢复独享前的捕捉模式' : `仅启用${mode.label}`
                    "
                    :title="
                      isSoloActive(mode.bit) ? '恢复独享前的捕捉模式' : `仅启用${mode.label}`
                    "
                    class="inline-flex items-center justify-center min-w-6 min-h-6 px-1 rounded-sm border border-transparent text-meta transition-opacity duration-100 ease-out motion-reduce:transition-none shrink-0 cursor-pointer hover:bg-surface-hover hover:text-foreground"
                    :class="
                      isSoloActive(mode.bit)
                        ? isEffectivelyActive
                          ? 'opacity-100 pointer-events-auto text-focus-accent'
                          : 'opacity-100 pointer-events-auto text-foreground'
                        : 'text-text-secondary opacity-0 pointer-events-none group-hover:opacity-100 group-hover:pointer-events-auto group-focus-within:opacity-100 group-focus-within:pointer-events-auto focus-visible:opacity-100 focus-visible:pointer-events-auto max-[640px]:opacity-100 max-[640px]:pointer-events-auto [@media(hover:none)]:opacity-100 [@media(hover:none)]:pointer-events-auto'
                    "
                    :data-testid="`btn-osnap-solo-${mode.id}`"
                    @click.stop="handleSolo(mode.bit)"
                  >
                    {{ isSoloActive(mode.bit) ? '恢复' : '仅' }}
                  </button>
                </div>
              </div>
            </div>
          </div>

          <!-- Aperture + Live Preview + Tooltip Controls -->
          <div class="flex flex-col gap-1 px-3 py-1.5 border-t border-border-subtle">
            <div class="flex flex-col gap-1">
              <div class="flex items-center justify-between gap-2">
                <label for="osnap-aperture-slider" class="text-meta text-text-secondary">
                  靶框捕捉半径
                </label>
                <div class="inline-flex items-center gap-1.5">
                  <span
                    class="font-mono text-meta tabular-nums"
                    :class="enabled ? 'text-foreground' : 'text-text-secondary'"
                    data-testid="osnap-aperture-readout"
                  >
                    {{ aperturePx }} px
                  </span>
                  <span class="font-mono text-meta text-text-muted" aria-hidden="true">1:2</span>
                  <span
                    class="inline-flex items-center justify-center w-7 h-7 rounded-sm border border-border-subtle bg-surface-dim shrink-0"
                    :title="`靶框捕捉范围预览（半径 ${aperturePx} px，1:2 比例）`"
                    aria-hidden="true"
                    data-testid="osnap-aperture-preview"
                  >
                    <span
                      class="inline-flex items-center justify-center border border-dashed transition-all duration-100 ease-out motion-reduce:transition-none"
                      :class="isEffectivelyActive ? 'border-focus-accent-border' : 'border-outline'"
                      :style="{ width: `${aperturePx}px`, height: `${aperturePx}px` }"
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
                :aria-valuetext="`${aperturePx} px`"
                data-testid="osnap-aperture-slider"
                @update:model-value="emit('update:aperturePx', $event)"
              />
            </div>

            <label
              for="snap-tooltip-switch"
              class="flex items-center justify-between gap-2 min-h-8 cursor-pointer select-none"
              data-testid="snap-tooltip-row"
            >
              <span class="text-control" :class="enabled ? 'text-foreground' : 'text-text-secondary'">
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

            <div class="flex items-center justify-between gap-2">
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

        <!-- Upcoming Capabilities (Collapsed by default, zero developer jargon, static badges) -->
        <details
          class="group border-t border-border-subtle px-3 py-1.5"
          data-testid="osnap-upcoming-disclosure"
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

            <div class="flex flex-col gap-1.5">
              <div class="flex items-center justify-between gap-2">
                <span class="text-control text-text-muted">极轴追踪</span>
                <Badge
                  title="规划能力：极轴追踪（待实现）"
                  data-testid="snap-polar-tracking-disabled"
                >
                  待实现
                </Badge>
              </div>
              <div class="grid grid-cols-4 gap-1" role="group" aria-label="极轴增量角度（待实现）">
                <span
                  v-for="deg in POLAR_ANGLE_PRESETS"
                  :key="deg"
                  title="规划能力：极轴增量角度（待实现）"
                  class="inline-flex items-center justify-center h-6 rounded-sm border border-border-subtle bg-surface-dim font-mono text-meta text-text-muted tabular-nums"
                  :data-testid="`snap-polar-angle-${deg}`"
                >
                  {{ deg }}°
                </span>
              </div>
            </div>
          </div>
        </details>
      </div>
    </ScrollArea>
  </component>
</template>
