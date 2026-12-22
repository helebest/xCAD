<script setup lang="ts">
import { RiDeleteBinLine } from '@remixicon/vue';
import type { EvaluatedMeasurement } from '@xcad/sdk';
import { computed } from 'vue';
import { MEASURE_TOOL_LABELS } from '../measure-overlay';
import { Button } from './ui/button';

const props = defineProps<{
  open: boolean;
  item: EvaluatedMeasurement | null;
  leftPx: number;
  topPx: number;
}>();

const emit = defineEmits<{
  delete: [id: string];
}>();

const kindLabel = computed<string>(() => {
  if (!props.item) return '';
  return MEASURE_TOOL_LABELS[props.item.record.kind] ?? props.item.record.kind;
});
</script>

<template>
  <div
    v-if="open && item"
    role="toolbar"
    aria-label="选中测量记录操作胶囊"
    class="fixed z-[32] -translate-x-1/2 flex items-center gap-1.5 px-2 py-1 bg-surface-elevated backdrop-blur-md border border-border rounded-md shadow-capsule whitespace-nowrap"
    :style="{ left: `${leftPx}px`, top: `${topPx}px` }"
    data-testid="measure-selection-capsule"
    @pointerdown.stop
    @click.stop
  >
    <span
      class="px-1 font-sans text-meta leading-none font-medium text-foreground select-none"
      data-testid="measure-capsule-label"
    >
      {{ kindLabel }}
    </span>

    <span class="w-px h-3.5 bg-border shrink-0" aria-hidden="true"></span>

    <Button
      variant="ghost"
      size="sm"
      class="min-h-6 px-1.5 gap-1 font-sans text-meta leading-none text-status-danger"
      data-testid="btn-measure-capsule-delete"
      @click="emit('delete', item.record.id)"
    >
      <RiDeleteBinLine class="w-3.5 h-3.5 shrink-0" aria-hidden="true" />
      <span>删除</span>
    </Button>
  </div>
</template>
