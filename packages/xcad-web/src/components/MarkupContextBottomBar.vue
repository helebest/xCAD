<script setup lang="ts">
import { RiCheckLine } from '@remixicon/vue';
import type { MarkupReviewRegionShape, MarkupTextBorderStyle } from '@xcad/sdk';
import { computed } from 'vue';
import { Button } from './ui/button';

export type MarkupContextBarMode = 'cloud' | 'review-stage-1' | 'review-stage-2' | 'leader';

const REGION_SHAPE_OPTIONS: readonly { id: MarkupReviewRegionShape; label: string; prompt: string }[] = [
  { id: 'rect-cloud', label: '矩形云线', prompt: '按下拖动绘制矩形云线' },
  { id: 'freehand-cloud', label: '自由云线', prompt: '按下拖动绘制云线' },
  { id: 'rect', label: '矩形', prompt: '按下拖动绘制矩形框' },
  { id: 'ellipse', label: '椭圆', prompt: '按下拖动绘制椭圆框' },
  { id: 'circle', label: '圆', prompt: '按下拖动绘制圆形框' },
];

const BORDER_STYLE_OPTIONS: readonly { id: MarkupTextBorderStyle; label: string }[] = [
  { id: 'all-border', label: '全边框' },
  { id: 'bottom-border', label: '下划线' },
  { id: 'no-border', label: '无边框' },
];

const props = withDefaults(
  defineProps<{
    open: boolean;
    mode: MarkupContextBarMode;
    regionShape: MarkupReviewRegionShape;
    borderStyle: MarkupTextBorderStyle;
    leaderHasStart?: boolean;
  }>(),
  {
    leaderHasStart: false,
  },
);

const emit = defineEmits<{
  'update:regionShape': [shape: MarkupReviewRegionShape];
  'update:borderStyle': [style: MarkupTextBorderStyle];
  done: [];
}>();

const promptText = computed<string>(() => {
  if (props.mode === 'cloud') {
    return '按下拖动绘制云线';
  }
  if (props.mode === 'review-stage-1') {
    const found = REGION_SHAPE_OPTIONS.find((o) => o.id === props.regionShape);
    return found?.prompt ?? '按下拖动绘制矩形云线';
  }
  if (props.mode === 'review-stage-2') {
    return '点击确定文本框位置';
  }
  return props.leaderHasStart ? '点击确定文本框位置' : '点击确定引线起点';
});
</script>

<template>
  <div
    v-if="open"
    role="region"
    aria-label="批注上下文操作栏"
    class="fixed bottom-[58px] [@media(pointer:coarse)]:bottom-[64px] left-1/2 -translate-x-1/2 z-[24] flex flex-wrap items-center justify-center gap-2 max-w-[calc(100vw-24px)] px-3 py-1.5 bg-surface-elevated backdrop-blur-md border border-border rounded-md shadow-capsule max-[640px]:px-2 max-[640px]:py-1.5 max-[640px]:gap-1.5"
    data-testid="markup-context-bottom-bar"
    :data-context-mode="mode"
  >
    <span
      class="text-control font-medium text-focus-accent whitespace-nowrap shrink-0"
      data-testid="markup-context-prompt"
    >
      {{ promptText }}
    </span>

    <span class="w-px h-3.5 bg-border shrink-0 max-[640px]:hidden" aria-hidden="true"></span>

    <!-- Review Stage 1: 5 Region Shapes -->
    <div
      v-if="mode === 'review-stage-1'"
      class="inline-flex flex-wrap items-center gap-1"
      role="radiogroup"
      aria-label="审图区域框型"
    >
      <button
        v-for="opt in REGION_SHAPE_OPTIONS"
        :key="opt.id"
        type="button"
        role="radio"
        :aria-checked="regionShape === opt.id ? 'true' : 'false'"
        :data-testid="`review-shape-${opt.id}`"
        class="px-2 py-0.5 min-h-6 rounded-sm border text-meta whitespace-nowrap cursor-pointer transition-colors duration-150 ease-out"
        :class="
          regionShape === opt.id
            ? 'border-focus-accent-border bg-focus-accent-surface text-focus-accent font-medium'
            : 'border-border bg-surface-dim text-text-secondary hover:border-outline hover:text-foreground'
        "
        @click="emit('update:regionShape', opt.id)"
      >
        {{ opt.label }}
      </button>
    </div>

    <!-- Review Stage 2: 3 Text Box Border Styles -->
    <div
      v-else-if="mode === 'review-stage-2'"
      class="inline-flex flex-wrap items-center gap-1"
      role="radiogroup"
      aria-label="审图文本框边框样式"
    >
      <button
        v-for="opt in BORDER_STYLE_OPTIONS"
        :key="opt.id"
        type="button"
        role="radio"
        :aria-checked="borderStyle === opt.id ? 'true' : 'false'"
        :data-testid="`review-border-${opt.id}`"
        class="px-2 py-0.5 min-h-6 rounded-sm border text-meta whitespace-nowrap cursor-pointer transition-colors duration-150 ease-out"
        :class="
          borderStyle === opt.id
            ? 'border-focus-accent-border bg-focus-accent-surface text-focus-accent font-medium'
            : 'border-border bg-surface-dim text-text-secondary hover:border-outline hover:text-foreground'
        "
        @click="emit('update:borderStyle', opt.id)"
      >
        {{ opt.label }}
      </button>
    </div>

    <span
      v-if="mode === 'review-stage-1' || mode === 'review-stage-2'"
      class="w-px h-3.5 bg-border shrink-0 max-[640px]:hidden"
      aria-hidden="true"
    ></span>

    <Button
      variant="ghost"
      size="sm"
      class="min-h-6 px-2 gap-1 text-status-success whitespace-nowrap shrink-0"
      aria-label="完成并退出到平移"
      data-testid="btn-markup-context-done"
      @click="emit('done')"
    >
      <RiCheckLine class="w-[14px] h-[14px] shrink-0" aria-hidden="true" />
      <span>完成</span>
    </Button>
  </div>
</template>
