<script setup lang="ts">
import { RiCloseLine, RiCrosshair2Line } from '@remixicon/vue';
import { SNAP_MASK_ALL } from '@xcad/sdk';
import { computed } from 'vue';
import { SNAP_MODE_DESCRIPTORS } from '../snap-overlay';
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
  }>(),
  {
    embedded: false,
    standby: false,
    showTooltip: true,
    hasBasePoint: false,
  },
);

const emit = defineEmits<{
  close: [];
  'update:enabled': [value: boolean];
  'update:mask': [value: number];
  'update:aperturePx': [value: number];
  'update:showTooltip': [value: boolean];
  'clear-base-point': [];
}>();

const activeModeCount = computed(() =>
  SNAP_MODE_DESCRIPTORS.reduce((acc, mode) => acc + ((props.mask & mode.bit) !== 0 ? 1 : 0), 0),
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
  <component
    :is="embedded ? 'div' : FloatingPanel"
    v-bind="
      embedded
        ? {
            class: standby
              ? 'flex flex-col max-h-[min(360px,max(180px,calc(50dvh-180px)),calc(100dvh-var(--xcad-topbar-offset,60px)-64px))] overflow-hidden'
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
      <RiCrosshair2Line class="w-[15px] h-[15px] text-focus-accent shrink-0" aria-hidden="true" />
    </template>

    <template v-if="!embedded" #title-meta>
      <Badge mono data-testid="osnap-active-count">{{ activeModeCount }}/7</Badge>
    </template>

    <template v-if="!embedded" #actions>
      <Button
        variant="subtle"
        size="sm"
        class="px-1.5 min-w-0 min-h-6 text-meta"
        data-testid="btn-osnap-select-all"
        @click="handleSelectAll"
      >
        全选
      </Button>
      <Button
        variant="subtle"
        size="sm"
        class="px-1.5 min-w-0 min-h-6 text-meta"
        data-testid="btn-osnap-clear-all"
        @click="handleClearAll"
      >
        清空
      </Button>
    </template>

    <div
      v-if="embedded"
      class="flex items-center justify-between gap-2 px-3 py-2 border-b border-border shrink-0"
    >
      <div class="flex items-center gap-1.5 min-w-0">
        <RiCrosshair2Line class="w-[15px] h-[15px] text-focus-accent shrink-0" aria-hidden="true" />
        <h2 id="snap-settings-title" class="m-0 text-section font-medium text-foreground truncate">
          捕捉设置
        </h2>
        <Badge mono data-testid="osnap-active-count">{{ activeModeCount }}/7</Badge>
      </div>
      <div class="flex items-center gap-1 shrink-0">
        <Button
          variant="subtle"
          size="sm"
          class="px-1.5 min-w-0 min-h-6 text-meta"
          data-testid="btn-osnap-select-all"
          @click="handleSelectAll"
        >
          全选
        </Button>
        <Button
          variant="subtle"
          size="sm"
          class="px-1.5 min-w-0 min-h-6 text-meta"
          data-testid="btn-osnap-clear-all"
          @click="handleClearAll"
        >
          清空
        </Button>
        <IconButton
          label="关闭捕捉设置"
          data-testid="snap-settings-close"
          @click="emit('close')"
        >
          <RiCloseLine class="w-[15px] h-[15px] shrink-0" aria-hidden="true" />
        </IconButton>
      </div>
    </div>

    <ScrollArea class="flex-1">
      <div class="flex flex-col divide-y divide-border-subtle">
        <!-- Master F3 Toggle -->
        <div class="flex items-center justify-between gap-2 px-3 py-2.5">
          <div class="flex flex-col gap-0.5 min-w-0">
            <label for="snap-master-switch" class="text-control font-medium text-foreground">
              启用自动对象捕捉
            </label>
            <span class="text-meta font-mono text-text-secondary">快捷键 F3</span>
          </div>
          <Switch
            id="snap-master-switch"
            :model-value="enabled"
            data-testid="snap-master-switch"
            @update:model-value="emit('update:enabled', $event)"
          />
        </div>

        <!-- 8 Snap Modes (7 real WASM + 8th 切点 honestly disabled 待实现) -->
        <div class="flex flex-col gap-1 px-2.5 py-2" role="group" aria-label="对象捕捉模式">
          <label
            v-for="mode in SNAP_MODE_DESCRIPTORS"
            :key="mode.id"
            class="flex items-center justify-between gap-2 px-1.5 py-1 rounded-sm cursor-pointer hover:bg-surface-hover transition-colors duration-150 ease-out"
          >
            <span class="inline-flex items-center gap-2 min-w-0">
              <span
                class="inline-flex items-center justify-center w-4 h-4 font-mono text-meta shrink-0"
                :class="isModeEnabled(mode.bit) && enabled ? 'text-focus-accent' : 'text-text-secondary'"
                aria-hidden="true"
              >
                {{ mode.symbol }}
              </span>
              <span class="text-control text-foreground truncate">{{ mode.label }}</span>
            </span>
            <Switch
              :model-value="isModeEnabled(mode.bit)"
              :data-testid="`osnap-mode-${mode.id}`"
              @update:model-value="toggleMode(mode.bit, $event)"
            />
          </label>

          <!-- 8th mode: 切点 (not yet implemented in WASM engine) -->
          <div class="flex items-center justify-between gap-2 px-1.5 py-1 rounded-sm opacity-60">
            <span class="inline-flex items-center gap-2 min-w-0">
              <span
                class="inline-flex items-center justify-center w-4 h-4 font-mono text-meta text-text-muted shrink-0"
                aria-hidden="true"
              >
                ⊘
              </span>
              <span class="text-control text-text-muted truncate">切点</span>
              <span class="text-meta text-text-muted">待实现</span>
            </span>
            <button
              type="button"
              disabled
              title="待实现：需 WASM 引擎切点捕捉支持"
              aria-label="切点捕捉（待实现）"
              class="inline-flex items-center justify-center h-5 px-2 rounded-sm border border-border-subtle bg-surface-dim text-meta text-text-muted cursor-not-allowed"
              data-testid="osnap-mode-tangent-disabled"
            >
              关闭
            </button>
          </div>
        </div>

        <!-- Polar Tracking (Honestly Disabled 待实现) -->
        <div class="flex flex-col gap-2 px-3 py-2.5 opacity-65">
          <div class="flex items-center justify-between gap-2">
            <div class="flex flex-col gap-0.5 min-w-0">
              <span class="text-control font-medium text-text-muted">极轴追踪</span>
              <span class="text-meta text-text-muted">待实现：需 WASM 极轴追踪求解支持</span>
            </div>
            <button
              type="button"
              disabled
              title="待实现：需 WASM 极轴追踪求解支持"
              aria-label="极轴追踪（待实现）"
              class="inline-flex items-center justify-center h-6 px-2 rounded-sm border border-border-subtle bg-surface-dim text-meta text-text-muted cursor-not-allowed"
              data-testid="snap-polar-tracking-disabled"
            >
              待实现
            </button>
          </div>

          <div class="grid grid-cols-4 gap-1" role="group" aria-label="极轴增量角度（待实现）">
            <button
              v-for="deg in POLAR_ANGLE_PRESETS"
              :key="deg"
              type="button"
              disabled
              title="待实现：需 WASM 极轴追踪求解支持"
              class="h-7 rounded-sm border border-border-subtle bg-surface-dim font-mono text-meta text-text-muted tabular-nums cursor-not-allowed"
              :data-testid="`snap-polar-angle-${deg}`"
            >
              {{ deg }}°
            </button>
          </div>
        </div>

        <!-- Aperture & Tooltip Controls (100% real) -->
        <div class="flex flex-col gap-2.5 px-3 py-2.5">
          <div class="flex flex-col gap-1.5">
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
              :aria-valuetext="`${aperturePx} px`"
              data-testid="osnap-aperture-slider"
              @update:model-value="emit('update:aperturePx', $event)"
            />
          </div>

          <div class="flex items-center justify-between gap-2">
            <label for="snap-tooltip-switch" class="text-control text-foreground">
              显示捕捉提示标签
            </label>
            <Switch
              id="snap-tooltip-switch"
              :model-value="Boolean(showTooltip)"
              data-testid="snap-tooltip-switch"
              @update:model-value="emit('update:showTooltip', $event)"
            />
          </div>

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
    </ScrollArea>
  </component>
</template>
