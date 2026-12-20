<script setup lang="ts">
import { RiDeleteBinLine, RiEyeLine, RiImage2Line } from '@remixicon/vue';
import type { AnnotationItem } from '@xcad/sdk';
import { computed } from 'vue';
import { MARKUP_KIND_LABELS } from '../markup-overlay';
import { Button } from './ui/button';

const props = defineProps<{
  open: boolean;
  item: AnnotationItem | null;
  leftPx: number;
  topPx: number;
  canDelete: boolean;
}>();

const emit = defineEmits<{
  detail: [item: AnnotationItem];
  delete: [annotationId: string];
}>();

const kindLabel = computed<string>(() => {
  if (!props.item) return '';
  return MARKUP_KIND_LABELS[props.item.kind] ?? props.item.kind;
});

const isPhotoPinWithImages = computed<boolean>(
  () => props.item?.kind === 'photo-pin' && (props.item.attachments?.length ?? 0) > 0,
);
</script>

<template>
  <div
    v-if="open && item"
    role="toolbar"
    aria-label="选中批注操作胶囊"
    class="fixed z-[32] -translate-x-1/2 flex items-center gap-1.5 px-2 py-1 bg-surface-elevated backdrop-blur-md border border-border rounded-md shadow-capsule whitespace-nowrap"
    :style="{ left: `${leftPx}px`, top: `${topPx}px` }"
    data-testid="markup-selection-capsule"
  >
    <span
      class="px-1 text-meta font-medium text-foreground select-none"
      data-testid="selection-capsule-label"
    >
      {{ kindLabel }}
    </span>

    <span class="w-px h-3.5 bg-border shrink-0" aria-hidden="true"></span>

    <Button
      variant="ghost"
      size="sm"
      class="min-h-6 px-1.5 gap-1 text-meta"
      data-testid="btn-selection-capsule-detail"
      @click="emit('detail', item)"
    >
      <RiImage2Line v-if="isPhotoPinWithImages" class="w-3.5 h-3.5 shrink-0" aria-hidden="true" />
      <RiEyeLine v-else class="w-3.5 h-3.5 shrink-0" aria-hidden="true" />
      <span>{{ isPhotoPinWithImages ? '查看照片' : '详情' }}</span>
    </Button>

    <Button
      v-if="canDelete"
      variant="ghost"
      size="sm"
      class="min-h-6 px-1.5 gap-1 text-meta text-status-danger"
      data-testid="btn-selection-capsule-delete"
      @click="emit('delete', item.annotationId)"
    >
      <RiDeleteBinLine class="w-3.5 h-3.5 shrink-0" aria-hidden="true" />
      <span>删除</span>
    </Button>
  </div>
</template>
