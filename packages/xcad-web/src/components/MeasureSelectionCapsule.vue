<script setup lang="ts">
import { RiCheckLine, RiDeleteBinLine, RiFileCopyLine } from '@remixicon/vue';
import type { EvaluatedMeasurement } from '@xcad/sdk';
import { computed, onUnmounted, ref, watch } from 'vue';
import { MEASURE_TOOL_LABELS, formatMeasurementCopyText } from '../measure-overlay';
import { Button } from './ui/button';

const props = withDefaults(
  defineProps<{
    open: boolean;
    item: EvaluatedMeasurement | null;
    index1Based?: number;
    leftPx: number;
    topPx: number;
  }>(),
  {
    index1Based: 0,
  },
);

const emit = defineEmits<{
  copy: [item: EvaluatedMeasurement];
  delete: [id: string];
}>();

const copied = ref(false);
let copiedTimer: ReturnType<typeof setTimeout> | null = null;

function clearCopiedState(): void {
  if (copiedTimer) {
    clearTimeout(copiedTimer);
    copiedTimer = null;
  }
  copied.value = false;
}

watch(
  () => [props.open, props.item?.record.id ?? null],
  () => {
    clearCopiedState();
  },
);

const kindLabel = computed<string>(() => {
  if (!props.item) return '';
  return MEASURE_TOOL_LABELS[props.item.record.kind] ?? props.item.record.kind;
});

async function handleCopy(): Promise<void> {
  if (!props.item) return;
  const targetId = props.item.record.id;
  emit('copy', props.item);
  if (typeof navigator === 'undefined' || !navigator.clipboard?.writeText) {
    return;
  }
  try {
    const text = formatMeasurementCopyText(
      props.item,
      props.index1Based > 0 ? props.index1Based : undefined,
    );
    await navigator.clipboard.writeText(text);
    if (!props.open || props.item?.record.id !== targetId) {
      return;
    }
    copied.value = true;
    if (copiedTimer) clearTimeout(copiedTimer);
    copiedTimer = setTimeout(() => {
      copied.value = false;
      copiedTimer = null;
    }, 1200);
  } catch {
    clearCopiedState();
  }
}

onUnmounted(() => {
  clearCopiedState();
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
    <div class="inline-flex items-center gap-1 px-1 select-none">
      <span
        v-if="(index1Based ?? 0) > 0"
        class="font-sans text-meta leading-none font-medium text-focus-accent tabular-nums shrink-0"
        data-testid="measure-capsule-index"
      >
        M{{ index1Based }}
      </span>
      <span
        class="font-sans text-meta leading-none font-medium text-foreground"
        data-testid="measure-capsule-label"
      >
        {{ kindLabel }}
      </span>
    </div>

    <span class="w-px h-3.5 bg-border shrink-0" aria-hidden="true"></span>

    <Button
      variant="ghost"
      size="sm"
      class="min-h-6 px-1.5 gap-1 font-sans text-meta leading-none text-foreground"
      :aria-label="copied ? '已复制测量读数' : '复制测量读数'"
      data-testid="btn-measure-capsule-copy"
      @click="handleCopy"
    >
      <RiCheckLine
        v-if="copied"
        class="w-3.5 h-3.5 text-status-success shrink-0"
        aria-hidden="true"
      />
      <RiFileCopyLine v-else class="w-3.5 h-3.5 shrink-0" aria-hidden="true" />
      <span>{{ copied ? '已复制' : '复制' }}</span>
    </Button>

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
