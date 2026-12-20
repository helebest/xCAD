<script setup lang="ts">
import { RiCheckLine } from '@remixicon/vue';
import type { MeasureDisplayUnit } from '@xcad/sdk';
import { computed } from 'vue';
import { Button } from './ui/button';

const props = withDefaults(
  defineProps<{
    open: boolean;
    pickedCount: number;
    displayUnit: MeasureDisplayUnit;
    precision?: number;
    radius?: number;
    totalAngleDeg?: number;
    arcLength?: number;
    chordLength?: number;
  }>(),
  {
    precision: 2,
    radius: 0,
    totalAngleDeg: 0,
    arcLength: 0,
    chordLength: 0,
  },
);

const emit = defineEmits<{
  done: [];
}>();

const stepPrompt = computed<string>(() => {
  if (props.pickedCount <= 0) return '指定圆弧起点';
  if (props.pickedCount === 1) return '指定圆弧端点';
  return '指定圆弧上一点';
});

const safePrecision = computed<number>(() =>
  Number.isFinite(props.precision) ? Math.min(6, Math.max(0, Math.round(props.precision))) : 2,
);

function fmtVal(value: number): string {
  return Number.isFinite(value) ? value.toFixed(safePrecision.value) : (0).toFixed(safePrecision.value);
}

const radiusText = computed(() => `${fmtVal(props.radius)} ${props.displayUnit}`);
const angleText = computed(() => `${fmtVal(props.totalAngleDeg)}°`);
const arcLengthText = computed(() => `${fmtVal(props.arcLength)} ${props.displayUnit}`);
const chordLengthText = computed(() => `${fmtVal(props.chordLength)} ${props.displayUnit}`);
</script>

<template>
  <div
    v-if="open"
    role="status"
    aria-label="测量弧长实时读数栏"
    class="fixed bottom-[58px] [@media(pointer:coarse)]:bottom-[64px] left-1/2 -translate-x-1/2 z-[24] flex items-center gap-2.5 max-w-[calc(100vw-24px)] px-3 py-1.5 bg-surface-elevated backdrop-blur-md border border-border rounded-md shadow-capsule max-[720px]:flex-col max-[720px]:items-stretch max-[720px]:gap-1.5 max-[720px]:px-2.5 max-[720px]:py-2"
    data-testid="measure-arc-bottom-bar"
  >
    <div class="flex items-center justify-between gap-2 shrink-0 min-[720px]:contents">
      <span
        class="text-control font-medium text-focus-accent whitespace-nowrap min-[720px]:order-1"
        data-testid="measure-arc-step-prompt"
      >
        {{ stepPrompt }}
      </span>

      <span class="w-px h-3.5 bg-border shrink-0 max-[720px]:hidden min-[720px]:order-2" aria-hidden="true"></span>

      <span class="w-px h-3.5 bg-border shrink-0 max-[720px]:hidden min-[720px]:order-4" aria-hidden="true"></span>

      <Button
        variant="ghost"
        size="sm"
        class="min-h-6 px-2 gap-1 text-status-success whitespace-nowrap shrink-0 min-[720px]:order-5"
        aria-label="完成并退出到平移"
        data-testid="btn-measure-arc-done"
        @click="emit('done')"
      >
        <RiCheckLine class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
        <span>完成</span>
      </Button>
    </div>

    <div
      class="inline-flex items-center gap-2.5 text-meta min-[720px]:order-3 max-[720px]:grid max-[720px]:grid-cols-2 max-[720px]:gap-x-3 max-[720px]:gap-y-0.5"
    >
      <span class="inline-flex items-center gap-1 whitespace-nowrap">
        <span class="text-text-secondary">半径</span>
        <span
          class="font-mono font-medium text-foreground tabular-nums"
          data-testid="measure-arc-radius"
        >
          {{ radiusText }}
        </span>
      </span>

      <span class="inline-flex items-center gap-1 whitespace-nowrap">
        <span class="text-text-secondary">总角度</span>
        <span
          class="font-mono font-medium text-foreground tabular-nums"
          data-testid="measure-arc-angle"
        >
          {{ angleText }}
        </span>
      </span>

      <span class="inline-flex items-center gap-1 whitespace-nowrap">
        <span class="text-text-secondary">弧长</span>
        <span
          class="font-mono font-medium text-foreground tabular-nums"
          data-testid="measure-arc-length"
        >
          {{ arcLengthText }}
        </span>
      </span>

      <span class="inline-flex items-center gap-1 whitespace-nowrap">
        <span class="text-text-secondary">弦长</span>
        <span
          class="font-mono font-medium text-foreground tabular-nums"
          data-testid="measure-arc-chord"
        >
          {{ chordLengthText }}
        </span>
      </span>
    </div>
  </div>
</template>
